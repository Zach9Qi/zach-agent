//! 单模型实际连通探测（T-061）：向目标模型发起最小流式推理请求并测量首响延迟。
//!
//! 约束：
//! - 严格对齐 `sync_provider_models` / `refresh_provider_models` 的单次内存凭据隔离与防跨源复用边界；
//! - 钥匙串读回后发请求前经 `providers_write_lock` 屏障复检完整连接参数，随后释放写锁再发网络请求；
//! - 绝不改动 `providers.json`、`settings.json`、`policy.json` 或钥匙串内容。

use std::future::poll_fn;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_core::{
    CancelSource, ContentBlock, CredentialStore, Message, ModelRequest, ModelStreamEvent, Role,
    SecretString, duration_to_ms,
};

use crate::dto::{
    IpcError, IpcErrorCode, ProtocolKindDto, ProviderPresetIdDto, TestProviderModelInput,
    TestProviderModelResult, to_ipc_error,
};
use crate::provider_config::{CustomConnectionConfig, validate_model, validate_profile_id};
use crate::provider_presets::{ResolvedConnection, resolve_connection_spec};

use super::ChatRuntime;
use super::model_sync::SingleSecretCredentialStore;

/// 单次模型连通探测默认总超时（建连 + 等待首响）。
pub const DEFAULT_MODEL_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Anthropic 协议必填 `max_tokens`；取最小合法预算 16，OpenAI Chat / Responses 留空以兼容全部上游网关。
const ANTHROPIC_PROBE_MAX_TOKENS: u32 = 16;

const PROBE_CONFLICT_MESSAGE: &str = "连接配置在测试期间已变更，请重试";
const PROBE_TIMEOUT_MESSAGE: &str = "模型连通测试超时，请检查网络或服务地址";
const PROBE_EMPTY_STREAM_MESSAGE: &str = "上游模型未返回有效响应";

impl ChatRuntime {
    /// 针对目标连接与模型发起一次最小真实流式探测，返回归一化模型名与实测首响延迟（毫秒）。
    pub async fn test_provider_model(
        &self,
        input: TestProviderModelInput,
    ) -> Result<TestProviderModelResult, IpcError> {
        self.test_provider_model_with_timeout(input, DEFAULT_MODEL_PROBE_TIMEOUT)
            .await
    }

    /// 同 [`Self::test_provider_model`]，允许测试注入较短超时以确定性覆盖取消与超时错误路径。
    pub async fn test_provider_model_with_timeout(
        &self,
        input: TestProviderModelInput,
        timeout: Duration,
    ) -> Result<TestProviderModelResult, IpcError> {
        let model = validate_model(&input.model)?;
        let raw_custom = input.custom.as_ref().map(CustomConnectionConfig::from);
        let (mut resolved, normalized_custom) =
            resolve_connection_spec(input.preset, raw_custom.as_ref())?;

        let (provider_id, credentials, credential_key) = self
            .resolve_probe_credentials(
                input.profile_id.as_deref(),
                input.preset,
                normalized_custom.as_ref(),
                &mut resolved,
                input.api_key,
            )
            .await?;

        let provider = self.orchestrator.build_provider_for_connection(
            &provider_id,
            credential_key,
            &resolved,
            credentials,
        )?;

        let request = build_probe_request(resolved.protocol, &model);
        let cancel = CancelSource::new();
        let started = Instant::now();

        let probe_future = async {
            let mut stream = provider
                .stream(request, cancel.token())
                .await
                .map_err(|err| to_ipc_error(&err))?;

            let mut saw_any_event = false;
            while let Some(item) = poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
                match item {
                    Ok(ModelStreamEvent::BlockDelta { .. } | ModelStreamEvent::MessageStop) => {
                        cancel.cancel();
                        let latency_ms = duration_to_ms(started.elapsed());
                        return Ok(TestProviderModelResult { model, latency_ms });
                    }
                    Ok(_) => {
                        saw_any_event = true;
                    }
                    Err(err) => {
                        cancel.cancel();
                        return Err(to_ipc_error(&err));
                    }
                }
            }

            if saw_any_event {
                let latency_ms = duration_to_ms(started.elapsed());
                Ok(TestProviderModelResult { model, latency_ms })
            } else {
                Err(IpcError {
                    code: IpcErrorCode::ProviderError,
                    message: PROBE_EMPTY_STREAM_MESSAGE.to_owned(),
                    retryable: true,
                })
            }
        };

        match tokio::time::timeout(timeout, probe_future).await {
            Ok(result) => result,
            Err(_) => {
                cancel.cancel();
                Err(IpcError {
                    code: IpcErrorCode::ProviderError,
                    message: PROBE_TIMEOUT_MESSAGE.to_owned(),
                    retryable: true,
                })
            }
        }
    }

    async fn resolve_probe_credentials(
        &self,
        raw_profile_id: Option<&str>,
        preset: ProviderPresetIdDto,
        normalized_custom: Option<&CustomConnectionConfig>,
        resolved: &mut ResolvedConnection,
        ephemeral_api_key: Option<SecretString>,
    ) -> Result<(String, Arc<dyn CredentialStore>, String), IpcError> {
        if let Some(secret) = ephemeral_api_key {
            let raw = secret.expose();
            if raw.chars().any(char::is_control) {
                return Err(IpcError::invalid_input("API Key 不能包含控制字符"));
            }
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(IpcError::invalid_input("API Key 不能为空或纯空白"));
            }
            let ephemeral_key = "probe-ephemeral".to_owned();
            let store: Arc<dyn CredentialStore> = Arc::new(SingleSecretCredentialStore::new(
                ephemeral_key.clone(),
                SecretString::new(trimmed),
            ));
            let provider_id = raw_profile_id
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .unwrap_or("probe-ephemeral")
                .to_owned();
            return Ok((provider_id, store, ephemeral_key));
        }

        let Some(raw_id) = raw_profile_id else {
            return Err(IpcError::invalid_input(
                "未传入临时 API Key 时必须指定已保存的 profileId",
            ));
        };
        let profile_id = validate_profile_id(raw_id)?;
        let (saved_resolved, credential_key, profile_name) = {
            let snapshot = self.config.providers_snapshot();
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
            (saved_resolved, saved.credential_key(), saved.name.clone())
        };

        // 自定义配置未显式传 authMode 时沿用已保存配置的认证模式。
        if preset == ProviderPresetIdDto::Custom
            && normalized_custom
                .and_then(|custom| custom.auth_mode)
                .is_none()
        {
            resolved.auth_mode = saved_resolved.auth_mode;
        }

        let secret_result = self
            .orchestrator
            .credentials()
            .get_secret(&credential_key)
            .await;

        // 钥匙串读回后发请求前经写锁屏障复检完整连接参数，阻断并发改源写密钥的 TOCTOU 竞态；锁随即释放不阻塞写操作。
        {
            let _sync_barrier = self.config.lock_providers_write().await;
            let unchanged = self
                .config
                .providers_snapshot()
                .find_profile(&profile_id)
                .and_then(|current| current.resolve().ok())
                .is_some_and(|current| current == saved_resolved);
            if !unchanged {
                return Err(IpcError::invalid_input(PROBE_CONFLICT_MESSAGE));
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

        let store: Arc<dyn CredentialStore> = Arc::new(SingleSecretCredentialStore::new(
            credential_key.clone(),
            secret,
        ));
        Ok((profile_id, store, credential_key))
    }
}

fn build_probe_request(protocol: ProtocolKindDto, model: &str) -> ModelRequest {
    let max_tokens = match protocol {
        ProtocolKindDto::AnthropicMessages => Some(ANTHROPIC_PROBE_MAX_TOKENS),
        ProtocolKindDto::OpenAiChatCompletions | ProtocolKindDto::OpenAiResponses => None,
    };
    ModelRequest {
        model: model.to_owned(),
        system: None,
        messages: vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "Reply with OK.".to_owned(),
            }],
        }],
        tools: Vec::new(),
        max_tokens,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    }
}
