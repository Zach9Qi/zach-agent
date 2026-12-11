use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use agent_core::{
    BoxFuture, CancelToken, Context, ContextInput, CoreError, CredentialStore, PreparedContext,
    SecretString, Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolProgress,
    ToolResultContent,
};
use agent_runtime::{
    AuthModeDto, ChatRuntime, CustomConnectionDto, ProtocolKindDto, ProviderPresetIdDto,
    SaveProviderProfileInput,
};
use context_manager::ContextManagerPlugin;
use serde_json::json;
use tokio::sync::Notify;

use crate::common::{MemoryDriver, MockCredDriver, TempDir, TestCredentialStore, no_proxy_client};

pub fn temp_dir(tag: &str) -> TempDir {
    TempDir::created("t024", tag, Some("cfg"))
}

pub fn make_runtime(tmp: &TempDir, service: &str) -> (ChatRuntime, Arc<MemoryDriver>) {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        service,
        Arc::clone(&driver) as Arc<dyn MockCredDriver>,
    ));
    let runtime =
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client()).expect("构造失败");
    (runtime, driver)
}

pub fn preset_profile_input(
    id: &str,
    name: &str,
    preset: ProviderPresetIdDto,
    synced: &[&str],
    custom: &[&str],
    api_key: Option<&str>,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: id.into(),
        name: name.into(),
        preset,
        custom: None,
        max_output_tokens: None,
        synced_models: synced.iter().map(|s| (*s).to_owned()).collect(),
        custom_models: custom.iter().map(|s| (*s).to_owned()).collect(),
        api_key: api_key.map(SecretString::new),
        clear_api_key: false,
        activate: Some(false),
        preferred_model: None,
        model_context_windows: Default::default(),
    }
}

pub fn custom_chat_profile_input(
    id: &str,
    name: &str,
    base_url: String,
    synced: &[&str],
    custom: &[&str],
    api_key: Option<&str>,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: id.into(),
        name: name.into(),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol: ProtocolKindDto::OpenAiChatCompletions,
            base_url,
            auth_mode: None,
            include_usage: Some(true),
        }),
        max_output_tokens: None,
        synced_models: synced.iter().map(|s| (*s).to_owned()).collect(),
        custom_models: custom.iter().map(|s| (*s).to_owned()).collect(),
        api_key: api_key.map(SecretString::new),
        clear_api_key: false,
        activate: Some(false),
        preferred_model: None,
        model_context_windows: Default::default(),
    }
}

pub fn custom_anthropic_profile_input(
    id: &str,
    name: &str,
    base_url: String,
    auth_mode: AuthModeDto,
    synced: &[&str],
    custom: &[&str],
    api_key: Option<&str>,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: id.into(),
        name: name.into(),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url,
            auth_mode: Some(auth_mode),
            include_usage: None,
        }),
        max_output_tokens: None,
        synced_models: synced.iter().map(|s| (*s).to_owned()).collect(),
        custom_models: custom.iter().map(|s| (*s).to_owned()).collect(),
        api_key: api_key.map(SecretString::new),
        clear_api_key: false,
        activate: Some(false),
        preferred_model: None,
        model_context_windows: Default::default(),
    }
}

pub fn custom_responses_profile_input(
    id: &str,
    name: &str,
    base_url: String,
    synced: &[&str],
    custom: &[&str],
    api_key: Option<&str>,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: id.into(),
        name: name.into(),
        preset: ProviderPresetIdDto::Custom,
        custom: Some(CustomConnectionDto {
            protocol: ProtocolKindDto::OpenAiResponses,
            base_url,
            auth_mode: None,
            include_usage: None,
        }),
        max_output_tokens: None,
        synced_models: synced.iter().map(|s| (*s).to_owned()).collect(),
        custom_models: custom.iter().map(|s| (*s).to_owned()).collect(),
        api_key: api_key.map(SecretString::new),
        clear_api_key: false,
        activate: Some(false),
        preferred_model: None,
        model_context_windows: Default::default(),
    }
}

pub struct EchoTool;

impl Tool for EchoTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "echo_step".into(),
            description: "回显步数".into(),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("ok".into())],
            is_error: false,
            display_text: None,
        })))
    }
}

pub struct SystemPromptContext {
    pub inner: ContextManagerPlugin,
    pub system: String,
}

impl Context for SystemPromptContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let system = self.system.clone();
        Box::pin(async move {
            let mut prepared = self.inner.prepare(input).await?;
            prepared.system = Some(system);
            Ok(prepared)
        })
    }
}

#[derive(Default)]
struct CredentialGateConfig {
    get_block: Option<(String, bool, Arc<Notify>, Arc<Notify>)>,
    get_done: Option<(String, Arc<Notify>)>,
    set_block_after_write: Option<(String, Arc<Notify>, Arc<Notify>)>,
}

#[derive(Default)]
pub struct GatedCredentialStore {
    entries: Mutex<HashMap<String, String>>,
    gates: Mutex<CredentialGateConfig>,
}

impl GatedCredentialStore {
    pub fn arm_get_block(
        &self,
        key: &str,
        read_before_wait: bool,
        entered: Arc<Notify>,
        release: Arc<Notify>,
    ) {
        self.gates.lock().expect("锁中毒").get_block =
            Some((key.to_owned(), read_before_wait, entered, release));
    }

    pub fn arm_get_done(&self, key: &str, done: Arc<Notify>) {
        self.gates.lock().expect("锁中毒").get_done = Some((key.to_owned(), done));
    }

    pub fn arm_set_block_after_write(&self, key: &str, written: Arc<Notify>, release: Arc<Notify>) {
        self.gates.lock().expect("锁中毒").set_block_after_write =
            Some((key.to_owned(), written, release));
    }
}

impl CredentialStore for GatedCredentialStore {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        let key_owned = key.to_owned();
        Box::pin(async move {
            let block = {
                let mut gates = self.gates.lock().expect("锁中毒");
                if gates
                    .get_block
                    .as_ref()
                    .is_some_and(|(target, _, _, _)| target == &key_owned)
                {
                    gates.get_block.take()
                } else {
                    None
                }
            };
            let found = match block {
                Some((_, true, entered, release)) => {
                    let pre_read = self
                        .entries
                        .lock()
                        .expect("锁中毒")
                        .get(&key_owned)
                        .cloned()
                        .map(SecretString::new);
                    entered.notify_waiters();
                    release.notified().await;
                    pre_read
                }
                Some((_, false, entered, release)) => {
                    entered.notify_waiters();
                    release.notified().await;
                    self.entries
                        .lock()
                        .expect("锁中毒")
                        .get(&key_owned)
                        .cloned()
                        .map(SecretString::new)
                }
                None => self
                    .entries
                    .lock()
                    .expect("锁中毒")
                    .get(&key_owned)
                    .cloned()
                    .map(SecretString::new),
            };
            let done = {
                let mut gates = self.gates.lock().expect("锁中毒");
                if gates
                    .get_done
                    .as_ref()
                    .is_some_and(|(target, _)| target == &key_owned)
                {
                    gates.get_done.take().map(|(_, notify)| notify)
                } else {
                    None
                }
            };
            if let Some(notify) = done {
                notify.notify_waiters();
            }
            Ok(found)
        })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        let key_owned = key.to_owned();
        let value = secret.expose().to_owned();
        Box::pin(async move {
            self.entries
                .lock()
                .expect("锁中毒")
                .insert(key_owned.clone(), value);
            let block = {
                let mut gates = self.gates.lock().expect("锁中毒");
                if gates
                    .set_block_after_write
                    .as_ref()
                    .is_some_and(|(target, _, _)| target == &key_owned)
                {
                    gates.set_block_after_write.take()
                } else {
                    None
                }
            };
            if let Some((_, written, release)) = block {
                written.notify_waiters();
                release.notified().await;
            }
            Ok(())
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        let key_owned = key.to_owned();
        Box::pin(async move {
            self.entries.lock().expect("锁中毒").remove(&key_owned);
            Ok(())
        })
    }
}
