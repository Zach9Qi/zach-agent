//! 上游可用模型列表同步与临时凭据边界（ADR-0013 第 1、2 节与 ADR-0021 第 5、6 节）。

use std::fmt;
use std::sync::Arc;

use agent_core::{BoxFuture, CancelSource, CoreError, CredentialStore, SecretString};
use provider_anthropic::AnthropicProvider;
use provider_openai_chat::OpenAiChatProvider;
use provider_openai_responses::OpenAiResponsesProvider;

use crate::dto::{
    IpcError, ProtocolKindDto, ProviderPresetIdDto, RefreshProviderModelsInput, RuntimeStatusDto,
    SyncProviderModelsInput, SyncProviderModelsResult, to_ipc_error,
};
use crate::provider_config::{
    CustomConnectionConfig, converge_profile_reasoning_efforts, validate_model_list,
    validate_profile_id, validate_provider_store_config,
};
use crate::provider_presets::{ResolvedConnection, resolve_connection_spec};

use super::ChatRuntime;

/// 仅在单次模型同步或连通探测调用期存活的内存只读凭据存储，绝不写入钥匙串或磁盘。
pub(super) struct SingleSecretCredentialStore {
    expected_key: String,
    secret: SecretString,
}

impl SingleSecretCredentialStore {
    pub(super) fn new(expected_key: String, secret: SecretString) -> Self {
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
    /// 基于已解析连接与指定凭据存储拉取上游模型列表（供 `sync_provider_models` 与后续 `refresh_provider_models` 复用）。
    pub(super) async fn fetch_models_for_connection(
        &self,
        resolved: &ResolvedConnection,
        credentials: Arc<dyn CredentialStore>,
        credential_key: String,
    ) -> Result<Vec<String>, IpcError> {
        let cancel = CancelSource::new();
        match resolved.protocol {
            ProtocolKindDto::AnthropicMessages => {
                let config = resolved
                    .to_anthropic_config(None, credential_key)
                    .ok_or_else(|| IpcError::internal_error("解析协议与 Anthropic 适配器不匹配"))?;
                let provider =
                    AnthropicProvider::with_client(config, credentials, self.http_client.clone());
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))
            }
            ProtocolKindDto::OpenAiChatCompletions => {
                let config = resolved
                    .to_openai_chat_config(None, credential_key)
                    .ok_or_else(|| {
                        IpcError::internal_error("解析协议与 OpenAI Chat 适配器不匹配")
                    })?;
                let provider =
                    OpenAiChatProvider::with_client(config, credentials, self.http_client.clone());
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))
            }
            ProtocolKindDto::OpenAiResponses => {
                let config = resolved
                    .to_openai_responses_config(None, credential_key)
                    .ok_or_else(|| {
                        IpcError::internal_error("解析协议与 OpenAI Responses 适配器不匹配")
                    })?;
                let provider = OpenAiResponsesProvider::with_client(
                    config,
                    credentials,
                    self.http_client.clone(),
                );
                provider
                    .list_models(cancel.token())
                    .await
                    .map_err(|err| to_ipc_error(&err))
            }
        }
    }

    /// 从上游列模型端点同步可用模型列表（ADR-0021 第 5、6 节密钥安全边界）。
    ///
    /// - 拒绝不支持列模型的预设（`supports_model_listing == false`），零凭据访问、零网络请求；
    /// - 传入 `Some(apiKey)`：校验非空无控制字符，仅在本次调用存活的内存存储中使用，绝不落盘或写钥匙串；
    /// - 未传 `apiKey`（`None`）：必须提供已存在 `profileId` 且解析后的四元组 `(preset, protocol, base_url, api_path_prefix)` 与已存配置一致，缺密钥返回 `MISSING_API_KEY`。
    pub async fn sync_provider_models(
        &self,
        input: SyncProviderModelsInput,
    ) -> Result<SyncProviderModelsResult, IpcError> {
        let raw_custom = input.custom.as_ref().map(CustomConnectionConfig::from);
        let (mut resolved, normalized_custom) =
            resolve_connection_spec(input.preset, raw_custom.as_ref())?;

        if !resolved.supports_model_listing {
            return Err(IpcError::invalid_input(
                "当前服务商预设不支持自动拉取模型列表，请使用内置默认模型或手动添加",
            ));
        }

        let (credentials, credential_key): (Arc<dyn CredentialStore>, String) = match input.api_key
        {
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
                let store: Arc<dyn CredentialStore> = Arc::new(SingleSecretCredentialStore::new(
                    ephemeral_key.clone(),
                    SecretString::new(trimmed),
                ));
                (store, ephemeral_key)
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
                let saved_resolved = saved.resolve()?;
                if saved_resolved.identity_tuple() != resolved.identity_tuple() {
                    return Err(IpcError::invalid_input(
                        "修改服务商预设、协议或 Base URL 后须重新输入 API Key 或先保存配置，不允许跨地址复用已存密钥",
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
                // 自定义配置未在本次同步请求中显式指定 authMode 时，沿用已保存配置的认证模式。
                if input.preset == ProviderPresetIdDto::Custom
                    && normalized_custom
                        .as_ref()
                        .and_then(|custom| custom.auth_mode)
                        .is_none()
                {
                    resolved.auth_mode = saved_resolved.auth_mode;
                }
                (Arc::clone(&self.credentials), key)
            }
        };

        let models = self
            .fetch_models_for_connection(&resolved, credentials, credential_key)
            .await?;
        Ok(SyncProviderModelsResult { models })
    }

    /// 按已落盘连接配置拉取上游模型列表并原子写回 `syncedModels`（ADR-0021 第 5、6 节）。
    ///
    /// - 仅接收 `profileId`，前置校验与网络拉取均不持有 `providers_write_lock`；
    /// - 写回阶段持写锁重读快照，若配置已删除或四元组 `(preset, protocol, base_url, api_path_prefix)`
    ///   已变更则拒绝写回并返回 `INVALID_INPUT`；
    /// - 仅替换 `syncedModels`（保留 `customModels`），按 ADR-0014 收敛 `reasoningEfforts` 与激活模型后原子落盘。
    pub async fn refresh_provider_models(
        &self,
        input: RefreshProviderModelsInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        const CONFLICT_MESSAGE: &str = "连接配置在同步期间已变更，请重试";

        let profile_id = validate_profile_id(&input.profile_id)?;
        let (resolved, credential_key, profile_name) = {
            let snapshot = self.providers_snapshot();
            let Some(saved) = snapshot.find_profile(&profile_id) else {
                return Err(IpcError::invalid_input(format!(
                    "连接配置 `{profile_id}` 不存在"
                )));
            };
            let resolved = saved.resolve()?;
            if !resolved.supports_model_listing {
                return Err(IpcError::invalid_input(
                    "当前服务商预设不支持自动拉取模型列表，请使用内置默认模型或手动添加",
                ));
            }
            (resolved, saved.credential_key(), saved.name.clone())
        };

        let secret_result = self.credentials.get_secret(&credential_key).await;

        // 钥匙串读回后发请求前经 providers_write_lock 屏障复检完整连接参数：
        // 若并发 save_provider_profile 已先写入新密钥（set_secret）但尚未落盘并刷新内存快照，
        // 此处等待写锁释放后即可看到新配置，拦截把新主机密钥发往旧地址的跨源 TOCTOU 竞态；
        // 同时在返回 MISSING_API_KEY 前捕获并发删除或 authMode 等连接参数变更，锁随即释放，不阻塞网络请求。
        {
            let _sync_barrier = self.providers_write_lock.lock().await;
            let unchanged = self
                .providers_snapshot()
                .find_profile(&profile_id)
                .and_then(|current| current.resolve().ok())
                .is_some_and(|current| current == resolved);
            if !unchanged {
                return Err(IpcError::invalid_input(CONFLICT_MESSAGE));
            }
        }

        let secret = match secret_result {
            Ok(Some(secret)) if !secret.expose().trim().is_empty() => secret,
            Ok(Some(_) | None) => {
                return Err(IpcError::missing_api_key(format!(
                    "连接配置 `{profile_name}` 尚未配置 API 密钥"
                )));
            }
            Err(err) => return Err(to_ipc_error(&err)),
        };

        // 用单次已读密钥快照隔离后续网络请求与重试，不持有 providers_write_lock。
        let credentials: Arc<dyn CredentialStore> = Arc::new(SingleSecretCredentialStore::new(
            credential_key.clone(),
            secret,
        ));
        let raw_models = self
            .fetch_models_for_connection(&resolved, credentials, credential_key)
            .await?;
        let synced_models = validate_model_list(&raw_models)?;

        let write_guard = self.providers_write_lock.lock().await;
        let mut next_store = self.providers_snapshot();
        let Some(profile) = next_store.profiles.iter_mut().find(|p| p.id == profile_id) else {
            return Err(IpcError::invalid_input(CONFLICT_MESSAGE));
        };
        let current_resolved = profile.resolve()?;
        if current_resolved.identity_tuple() != resolved.identity_tuple() {
            return Err(IpcError::invalid_input(CONFLICT_MESSAGE));
        }

        profile.synced_models = synced_models;
        profile.reasoning_efforts = converge_profile_reasoning_efforts(
            current_resolved.protocol,
            &profile.synced_models,
            &profile.custom_models,
            &profile.reasoning_efforts,
        );

        if next_store.active_profile_id.as_deref() == Some(profile_id.as_str()) {
            let keep_current = next_store
                .active_model
                .as_deref()
                .is_some_and(|model| profile.contains_model(model));
            if !keep_current {
                next_store.active_model = profile.first_available_model().map(str::to_owned);
            }
        }

        let validated_store = validate_provider_store_config(&next_store)?;
        self.persist_provider_store(&write_guard, validated_store)
            .await
    }
}
