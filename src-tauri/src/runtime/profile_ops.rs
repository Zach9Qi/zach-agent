//! 多 Provider 连接配置维护、上游模型同步与持久化安全策略写盘操作。

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelSource, CoreError, CredentialStore, ModelProvider, SecretString,
};
use provider_anthropic::{AnthropicConfig, AnthropicProvider};
use provider_openai_chat::{OpenAiChatConfig, OpenAiChatProvider};
use provider_openai_responses::{OpenAiResponsesConfig, OpenAiResponsesProvider};

use crate::dto::{
    DeleteProviderProfileInput, IpcError, PlatformDto, ProtocolKindDto, RuntimeStatusDto,
    SaveProviderProfileInput, SaveSecurityPolicyInput, SecurityPolicyDto, SetActiveModelInput,
    SetMaxStepsInput, SetModelReasoningEffortInput, SyncProviderModelsInput,
    SyncProviderModelsResult, to_ipc_error,
};
use crate::policy_config::{
    PersistentPolicyConfig, save_policy_config_atomic, validate_persistent_policy_config,
};
use crate::provider_config::{
    ProviderProfileConfig, ProviderStoreConfig, converge_profile_reasoning_efforts,
    profile_credential_key, save_provider_store_atomic, validate_base_url, validate_model,
    validate_model_list, validate_profile_id, validate_profile_name, validate_protocol_options,
    validate_provider_store_config, validate_reasoning_effort_for_protocol,
};
use crate::settings_config::{
    AppSettingsConfig, save_settings_config_atomic, validate_app_settings_config,
    validate_max_steps,
};

use super::ChatRuntime;

/// 仅在单次 `sync_provider_models` 调用期存活的内存只读凭据存储，绝不写入钥匙串或磁盘。
struct SingleSecretCredentialStore {
    expected_key: String,
    secret: SecretString,
}

impl SingleSecretCredentialStore {
    fn new(expected_key: String, secret: SecretString) -> Self {
        Self {
            expected_key,
            secret,
        }
    }
}

impl fmt::Debug for SingleSecretCredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SingleSecretCredentialStore")
            .field("expected_key", &self.expected_key)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

impl CredentialStore for SingleSecretCredentialStore {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        let matched = key == self.expected_key;
        let cloned = matched.then(|| self.secret.clone());
        Box::pin(async move { Ok(cloned) })
    }

    fn set_secret<'a>(
        &'a self,
        _key: &'a str,
        _secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async {
            Err(CoreError::Credential {
                message: "临时凭据存储不支持写入".into(),
            })
        })
    }

    fn delete_secret<'a>(&'a self, _key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async {
            Err(CoreError::Credential {
                message: "临时凭据存储不支持删除".into(),
            })
        })
    }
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
                self.credentials.get_secret(&profile.credential_key()).await,
                Ok(Some(secret)) if !secret.expose().trim().is_empty()
            );
            profiles.push(profile.to_dto(api_key_configured));
        }
        RuntimeStatusDto {
            platform: PlatformDto::current(),
            active_profile_id: providers.active_profile_id.clone(),
            active_model: providers.active_model.clone(),
            profiles,
            max_steps: settings.max_steps,
        }
    }

    /// 在调用方已持有 `providers_write_lock` 的前提下，将已校验服务商配置原子落盘、刷新内存快照并返回状态摘要。
    async fn persist_provider_store(
        &self,
        _write_guard: &tokio::sync::MutexGuard<'_, ()>,
        validated_store: ProviderStoreConfig,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let path = self.providers_path.clone();
        let store_for_disk = validated_store.clone();
        tauri::async_runtime::spawn_blocking(move || {
            save_provider_store_atomic(&path, &store_for_disk)
        })
        .await
        .map_err(|_| IpcError::internal_error("保存服务商配置后台任务异常终止"))??;

        {
            let mut guard = self
                .providers
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = validated_store.clone();
        }

        let settings = self.settings_snapshot();
        Ok(self
            .build_runtime_status_dto(&validated_store, &settings)
            .await)
    }

    pub(super) fn build_provider_for_profile(
        &self,
        profile: &ProviderProfileConfig,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Arc<dyn ModelProvider>, IpcError> {
        match profile.protocol {
            ProtocolKindDto::AnthropicMessages => {
                let cfg = profile
                    .to_anthropic_config()
                    .ok_or_else(|| IpcError::internal_error("构造 Anthropic 适配器配置失败"))?;
                Ok(Arc::new(AnthropicProvider::with_client(
                    cfg,
                    credentials,
                    self.http_client.clone(),
                )))
            }
            ProtocolKindDto::OpenAiChatCompletions => {
                let cfg = profile
                    .to_openai_chat_config()
                    .ok_or_else(|| IpcError::internal_error("构造 OpenAI Chat 适配器配置失败"))?;
                Ok(Arc::new(OpenAiChatProvider::with_client(
                    cfg,
                    credentials,
                    self.http_client.clone(),
                )))
            }
            ProtocolKindDto::OpenAiResponses => {
                let cfg = profile.to_openai_responses_config().ok_or_else(|| {
                    IpcError::internal_error("构造 OpenAI Responses 适配器配置失败")
                })?;
                Ok(Arc::new(OpenAiResponsesProvider::with_client(
                    cfg,
                    credentials,
                    self.http_client.clone(),
                )))
            }
        }
    }

    /// 读取当前宿主机平台、多 Profile 非敏感连接配置、通用运行偏好及各配置钥匙串状态（绝不含密钥明文）。
    pub async fn get_runtime_status(&self) -> RuntimeStatusDto {
        let providers = self.providers_snapshot();
        let settings = self.settings_snapshot();
        self.build_runtime_status_dto(&providers, &settings).await
    }

    /// 新增或更新单条连接配置与可选钥匙串凭据变更（契约见 ADR-0013 第 2、4 节）。
    ///
    /// 全部字段与跨字段一致性校验完成后才触碰钥匙串或磁盘，非法输入绝不产生副作用。
    pub async fn save_provider_profile(
        &self,
        input: SaveProviderProfileInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let id = validate_profile_id(&input.id)?;
        let name = validate_profile_name(&input.name)?;
        let base_url = validate_base_url(&input.base_url)?;
        let (anthropic, openai_chat) =
            validate_protocol_options(input.protocol, input.anthropic, input.openai_chat)?;
        let synced_models = validate_model_list(&input.synced_models)?;
        let custom_models = validate_model_list(&input.custom_models)?;

        let mut next_profile = ProviderProfileConfig {
            id: id.clone(),
            name,
            protocol: input.protocol,
            base_url,
            anthropic,
            openai_chat,
            synced_models,
            custom_models,
            reasoning_efforts: BTreeMap::new(),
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

        let write_guard = self.providers_write_lock.lock().await;

        let mut next_store = self.providers_snapshot();
        let editing_same_active = next_store.active_profile_id.as_deref() == Some(id.as_str());
        let should_recompute_active = input.activate == Some(true)
            || next_store.active_profile_id.is_none()
            || editing_same_active;

        let is_new_profile =
            if let Some(existing) = next_store.profiles.iter_mut().find(|p| p.id == id) {
                next_profile.reasoning_efforts = converge_profile_reasoning_efforts(
                    next_profile.protocol,
                    &next_profile.synced_models,
                    &next_profile.custom_models,
                    &existing.reasoning_efforts,
                );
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
            self.credentials
                .set_secret(&credential_key, secret)
                .await
                .map_err(|err| to_ipc_error(&err))?;
        } else if input.clear_api_key || is_new_profile {
            // 新建且未传 apiKey 时先幂等清掉同名旧钥匙串条目，阻断静默继承旧密钥（ADR-0021 第 1 节）。
            self.credentials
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
        let write_guard = self.providers_write_lock.lock().await;

        let mut next_store = self.providers_snapshot();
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
        self.credentials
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
        let write_guard = self.providers_write_lock.lock().await;

        let mut next_store = self.providers_snapshot();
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

    /// 设置或清除指定连接配置下某个模型的推理强度（ADR-0014 决策 6、9）。
    ///
    /// `effort: None` 删除该模型条目（回落“模型默认”）；Profile 不存在、模型不在可用列表
    /// 或档位不受该协议支持时返回 `INVALID_INPUT` 且不改盘。
    pub async fn set_model_reasoning_effort(
        &self,
        input: SetModelReasoningEffortInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let profile_id = validate_profile_id(&input.profile_id)?;
        let model = validate_model(&input.model)?;
        let write_guard = self.providers_write_lock.lock().await;

        let mut next_store = self.providers_snapshot();
        let Some(profile) = next_store.profiles.iter_mut().find(|p| p.id == profile_id) else {
            return Err(IpcError::invalid_input(format!(
                "连接配置 `{profile_id}` 不存在"
            )));
        };
        if !profile.contains_model(&model) {
            return Err(IpcError::invalid_input(format!(
                "模型 `{model}` 不属于连接配置 `{profile_id}` 的可用模型列表"
            )));
        }

        match input.effort {
            Some(effort) => {
                let validated_effort =
                    validate_reasoning_effort_for_protocol(profile.protocol, effort)?;
                profile.reasoning_efforts.insert(model, validated_effort);
            }
            None => {
                profile.reasoning_efforts.remove(&model);
            }
        }

        let validated_store = validate_provider_store_config(&next_store)?;
        self.persist_provider_store(&write_guard, validated_store)
            .await
    }

    /// 设置或清除全局单轮最大执行步数（只写 `settings.json`，`None` 不设上限，非空须在 `1..=1000`，ADR-0021 第 1 节）。
    pub async fn set_max_steps(
        &self,
        input: SetMaxStepsInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let max_steps = validate_max_steps(input.max_steps)?;
        let write_guard = self.settings_write_lock.lock().await;

        let mut next_settings = self.settings_snapshot();
        next_settings.max_steps = max_steps;
        let validated = validate_app_settings_config(&next_settings)?;

        let path = self.settings_path.clone();
        let for_disk = validated.clone();
        tauri::async_runtime::spawn_blocking(move || save_settings_config_atomic(&path, &for_disk))
            .await
            .map_err(|_| IpcError::internal_error("保存运行偏好配置后台任务异常终止"))??;

        {
            let mut guard = self
                .settings
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = validated.clone();
        }
        drop(write_guard);

        let providers = self.providers_snapshot();
        Ok(self.build_runtime_status_dto(&providers, &validated).await)
    }

    /// 从上游网关 `/v1/models` 同步可用模型列表（ADR-0013 第 1、2 节密钥安全边界）。
    ///
    /// - 传入 `Some(apiKey)`：校验非空无控制字符，仅在本次调用存活的内存存储中使用，绝不落盘或写钥匙串；
    /// - 未传 `apiKey`（`None`）：必须提供已存在 `profileId` 且 `(protocol, baseUrl)` 与已存配置一致（防止变更 URL 劫持已存密钥），缺密钥返回 `MISSING_API_KEY`。
    pub async fn sync_provider_models(
        &self,
        input: SyncProviderModelsInput,
    ) -> Result<SyncProviderModelsResult, IpcError> {
        let base_url = validate_base_url(&input.base_url)?;
        if input.protocol != ProtocolKindDto::AnthropicMessages && input.anthropic.is_some() {
            return Err(IpcError::invalid_input(
                "仅 anthropic_messages 协议允许传入 anthropic 专属选项",
            ));
        }

        let (credentials, credential_key, auth_mode): (Arc<dyn CredentialStore>, String, _) =
            match input.api_key {
                Some(secret) => {
                    let raw = secret.expose();
                    if raw.chars().any(char::is_control) {
                        return Err(IpcError::invalid_input("API Key 不能包含控制字符"));
                    }
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Err(IpcError::invalid_input("API Key 不能为空或纯空白"));
                    }
                    let ephemeral_key = "sync-ephemeral".to_owned();
                    let store: Arc<dyn CredentialStore> =
                        Arc::new(SingleSecretCredentialStore::new(
                            ephemeral_key.clone(),
                            SecretString::new(trimmed),
                        ));
                    let auth_mode = input.anthropic.unwrap_or_default().auth_mode;
                    (store, ephemeral_key, auth_mode)
                }
                None => {
                    let Some(raw_profile_id) = input.profile_id.as_deref() else {
                        return Err(IpcError::invalid_input(
                            "未传入临时 API Key 时必须指定已保存的 profileId",
                        ));
                    };
                    let profile_id = validate_profile_id(raw_profile_id)?;
                    let snapshot = self.providers_snapshot();
                    let Some(saved) = snapshot.find_profile(&profile_id) else {
                        return Err(IpcError::invalid_input(format!(
                            "连接配置 `{profile_id}` 不存在"
                        )));
                    };
                    if saved.protocol != input.protocol || saved.base_url != base_url {
                        return Err(IpcError::invalid_input(
                            "修改协议或 Base URL 后须重新输入 API Key 或先保存配置，不允许跨地址复用已存密钥",
                        ));
                    }
                    let key = saved.credential_key();
                    match self.credentials.get_secret(&key).await {
                        Ok(Some(secret)) => {
                            let is_blank = secret.expose().trim().is_empty();
                            drop(secret);
                            if is_blank {
                                return Err(IpcError::missing_api_key(format!(
                                    "连接配置 `{}` 尚未配置 API 密钥",
                                    saved.name
                                )));
                            }
                        }
                        Ok(None) => {
                            return Err(IpcError::missing_api_key(format!(
                                "连接配置 `{}` 尚未配置 API 密钥",
                                saved.name
                            )));
                        }
                        Err(err) => return Err(to_ipc_error(&err)),
                    }
                    let auth_mode = input
                        .anthropic
                        .or(saved.anthropic)
                        .unwrap_or_default()
                        .auth_mode;
                    (Arc::clone(&self.credentials), key, auth_mode)
                }
            };

        let cancel = CancelSource::new();
        let models = match input.protocol {
            ProtocolKindDto::AnthropicMessages => {
                let provider = AnthropicProvider::with_client(
                    AnthropicConfig {
                        base_url,
                        credential_key,
                        auth_mode: auth_mode.into(),
                        ..AnthropicConfig::default()
                    },
                    credentials,
                    self.http_client.clone(),
                );
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))?
            }
            ProtocolKindDto::OpenAiChatCompletions => {
                let provider = OpenAiChatProvider::with_client(
                    OpenAiChatConfig {
                        base_url,
                        credential_key,
                        ..OpenAiChatConfig::default()
                    },
                    credentials,
                    self.http_client.clone(),
                );
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))?
            }
            ProtocolKindDto::OpenAiResponses => {
                let provider = OpenAiResponsesProvider::with_client(
                    OpenAiResponsesConfig {
                        base_url,
                        credential_key,
                        ..OpenAiResponsesConfig::default()
                    },
                    credentials,
                    self.http_client.clone(),
                );
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))?
            }
        };

        Ok(SyncProviderModelsResult { models })
    }

    /// 读取当前持久化安全策略配置快照（含只读默认禁用路径基线与强制开启的高危基线状态）。
    #[must_use]
    pub fn get_security_policy(&self) -> SecurityPolicyDto {
        self.policy_snapshot().to_dto()
    }

    /// 校验并原子保存持久化安全策略（`policy.json`），保存成功后立即清空全部会话内存“始终允许”缓存。
    pub async fn save_security_policy(
        &self,
        input: SaveSecurityPolicyInput,
    ) -> Result<SecurityPolicyDto, IpcError> {
        let candidate = PersistentPolicyConfig {
            builtin_defaults: input.builtin_defaults,
            custom_rules: input.custom_rules,
            denied_path_patterns: input.denied_path_patterns,
        };
        let validated = validate_persistent_policy_config(&candidate)?;

        let _write_guard = self.policy_write_lock.lock().await;

        let path = self.policy_path.clone();
        let for_disk = validated.clone();
        tauri::async_runtime::spawn_blocking(move || save_policy_config_atomic(&path, &for_disk))
            .await
            .map_err(|_| IpcError::internal_error("保存安全策略后台任务异常终止"))??;

        {
            let mut guard = self
                .policy
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = validated.clone();
        }
        self.session_approvals.clear_all();

        Ok(validated.to_dto())
    }
}
