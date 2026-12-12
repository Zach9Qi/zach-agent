#![forbid(unsafe_code)]
//! `agent-runtime`：无头对话运行时、多协议配置、运行期审批信任、工作区工具装配与 IPC DTO（见 ADR-0024 第 1 节、ADR-0028）。
//!
//! 零桌面壳（`tauri`/`wry`/`tao`）、零系统钥匙串（`keyring`）与零 SQLite 生产依赖；
//! `Storage`、`CredentialStore` 与 `StreamSink` 均由调用方（Tauri 桌面壳、未来无头 CLI/Server 或测试）注入。

pub mod approval;
pub mod config_store;
pub mod dto;
pub mod model_catalog;
pub mod model_overrides;
pub mod model_refs;
pub mod policy_config;
pub mod provider_config;
pub mod provider_presets;
pub mod runtime;
pub mod session_projection;
pub mod settings_config;
#[cfg(test)]
mod test_support;
pub mod workspace;

pub use approval::{
    RuntimeTrustView, SessionTrust, SessionTrustDelta, WorkspaceRuntimeServices,
    WorkspaceToolsAndEngine, build_policy_config, build_tools_and_engine_with_runtime_services,
    build_workspace_tools_and_engine,
};
pub use config_store::{
    ConfigPaths, POLICY_CONFIG_FILENAME, PROVIDERS_CONFIG_FILENAME, SETTINGS_CONFIG_FILENAME,
};
pub use dto::{
    AppInfo, ApprovalDecisionDto, ApprovalMode, ApprovalPrompt, AuthModeDto, CancelRunAck,
    CancelRunInput, ChatMessageDto, ChatMessageRoleDto, ChatStreamEnvelope, ChatStreamEvent,
    CommandPrefixRuleDto, CompactSessionInput, CompactSessionOutcomeDto, CompactSessionResultDto,
    CompactionTriggerKindDto, ContextPricingTierDto, ContextStatusDto, ContextUsageSourceDto,
    CustomConnectionDto, DeleteProviderProfileInput, DeleteSessionAck, FlatModelPricingDto,
    ImageSourceDto, IpcError, IpcErrorCode, MetadataSourceDto, ModelOverrideDto, ModelPricingDto,
    ModelRefDto, PartialUsageDto, PathAccessKind, PlatformDto, ProtocolKindDto, ProviderPresetDto,
    ProviderPresetIdDto, ProviderProfileDto, ReasoningEffortDto, RefreshProviderModelsInput,
    RememberOption, RememberPayload, RememberScope, RenameSessionInput, ResolveApprovalAck,
    ResolveApprovalInput, ResolvedModelMetaDto, RevokeTrustTargetDto, RevokeWorkspaceTrustInput,
    RewindAffectedFileDto, RewindFileActionDto, RewindPreviewDto, RewindSessionInput,
    RewindSessionResultDto, RunFinishedOutcomeDto, RuntimeStatusDto, SaveProviderProfileInput,
    SaveSecurityPolicyInput, SecurityPolicyDto, SendMessageInput, SessionCompactionDto,
    SessionCostSummaryDto, SessionDetailDto, SessionIdInput, SessionSummaryDto,
    SetActiveModelInput, SetCompactionSettingsInput, SetMaxStepsInput, SetModelFavoriteInput,
    SetReasoningEffortInput, SetSessionApprovalModeInput, SetSessionWorkspaceInput,
    SetTerminalShellInput, ShellKind, StartRunAck, StopReasonDto, SyncProviderModelsInput,
    SyncProviderModelsResult, TerminalAttachInput, TerminalCloseInput, TerminalCommandStateDto,
    TerminalCreateInput, TerminalCwdTrustDto, TerminalRegistryEventDto, TerminalResizeInput,
    TerminalSessionDto, TerminalShellKindDto, TerminalShellOptionDto, TerminalShellPreferenceDto,
    TerminalShellSyntaxDto, TerminalShellsDto, TerminalSnapshotDto, TerminalStreamEventDto,
    TerminalWriteInput, TestProviderModelInput, TestProviderModelResult, TokenUsageDto,
    ToolCallStatusDto, ToolOutputChannelDto, ToolOutputDto, ToolResultContentDto, TraceStepDto,
    TraceStepStatusDto, TraceToolCallDto, WorkspaceExtraDirDto, WorkspaceTrustEntryDto,
    project_agent_event, redact_sensitive_text, to_ipc_error,
};
pub use model_catalog::{
    CatalogIndex, CatalogModelSpec, ModelCatalog, calculate_step_cost_micro_usd, embedded_catalog,
    parse_embedded_catalog_strict, preset_catalog_key, resolve_model_meta,
    resolve_models_for_preset,
};
pub use model_overrides::{
    FlatModelPricingConfig, MAX_MODEL_DISPLAY_NAME_CHARS, MAX_MODEL_MAX_OUTPUT_TOKENS,
    MAX_MODEL_PRICE_PER_MILLION, MIN_MODEL_MAX_OUTPUT_TOKENS, ModelOverrideConfig,
    validate_model_override_dtos, validate_model_overrides, validate_single_model_override,
};
pub use policy_config::{
    DEFAULT_PROTECTED_PATHS, PersistentPolicyConfig, WorkspaceTrustDelta,
    load_policy_config_or_default, normalize_trust_path_key, save_policy_config_atomic,
    trust_paths_equivalent, validate_persistent_policy_config, validate_protected_paths,
};
pub use provider_config::{
    CustomConnectionConfig, MAX_MAX_OUTPUT_TOKENS, MAX_MODEL_CONTEXT_WINDOW, MAX_MODEL_ID_CHARS,
    MAX_RECENT_MODELS, MIN_MAX_OUTPUT_TOKENS, MIN_MODEL_CONTEXT_WINDOW, ModelRefConfig,
    NormalizedOrigin, ProviderProfileConfig, ProviderStoreConfig, converge_model_refs,
    extract_normalized_origin, infer_openai_chat_system_role, load_provider_store_or_default,
    profile_credential_key, record_recent_model, save_provider_store_atomic, validate_base_url,
    validate_custom_connection, validate_max_output_tokens,
    validate_max_output_tokens_for_protocol, validate_model, validate_model_list,
    validate_profile_id, validate_profile_name, validate_provider_profile,
    validate_provider_store_config,
};
pub use provider_presets::{
    PROVIDER_PRESETS, ProviderPresetSpec, ResolvedConnection, find_provider_preset,
    list_provider_preset_dtos, resolve_connection_spec,
};
pub use runtime::{
    ChatRuntime, CompactSlotGuard, DATABASE_FILENAME, DEFAULT_MODEL_PROBE_TIMEOUT, DeleteSlotGuard,
    InMemoryStorage, LiveModelProgressTracker, MAX_COMPACT_FOCUS_CHARS, MAX_STREAM_LINE_BYTES,
    OVERLONG_LINE_PLACEHOLDER, RewindSlotGuard, RunRegistry, StreamSink, TerminalRegistrySink,
    TerminalStreamSink, ToolOutputLineRedactor, TurnFileSnapshotHook, WorkspaceSlotGuard,
    finish_tool_output_redactor, new_tool_output_line_redactor,
};
pub use session_projection::{project_session_detail, project_session_detail_with_context};
pub use settings_config::{
    AppSettingsConfig, MAX_MAX_STEPS, MIN_MAX_STEPS, load_settings_config_or_default,
    save_settings_config_atomic, validate_app_settings_config,
    validate_auto_compact_threshold_percent, validate_max_steps,
    validate_universal_reasoning_effort,
};
pub use workspace::validate_and_canonicalize_workspace_root;
