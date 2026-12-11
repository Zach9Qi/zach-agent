#![forbid(unsafe_code)]
//! `agent-runtime`：无头对话运行时、多协议配置、运行期审批记忆、工作区工具装配与 IPC DTO（见 ADR-0024 第 1 节）。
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
    AlwaysGrantRollback, DEFAULT_DENIED_PATH_PATTERNS, SafeCommandPrefix, SessionAlwaysGrant,
    SessionApprovalHook, SessionApprovalStore, UNBOUND_WORKSPACE_APPROVAL_KEY,
    WorkspaceRuntimeServices, WorkspaceToolsAndEngine, build_default_policy_config,
    build_policy_config_for_tools, build_policy_config_from_settings,
    build_unbound_terminal_tools_and_engine, build_workspace_tools_and_engine,
    build_workspace_tools_and_engine_with_policy,
    build_workspace_tools_and_engine_with_policy_and_tools,
    build_workspace_tools_and_engine_with_runtime_services,
    build_workspace_tools_and_engine_with_snapshot_recorder, classify_safe_command_prefix_for,
    has_explicit_ask_or_deny_rule, has_unquoted_redirection_or_wildcard_for,
    is_eligible_for_session_always, validate_always_upgrade,
};
pub use config_store::{
    ConfigPaths, POLICY_CONFIG_FILENAME, PROVIDERS_CONFIG_FILENAME, SETTINGS_CONFIG_FILENAME,
};
pub use dto::{
    AppInfo, ApprovalDecisionDto, ApprovalRiskLevelDto, AuthModeDto, BuiltinToolDefaultsDto,
    BuiltinToolPolicyActionDto, CancelRunAck, CancelRunInput, ChatMessageDto, ChatMessageRoleDto,
    ChatStreamEnvelope, ChatStreamEvent, CompactSessionInput, CompactSessionOutcomeDto,
    CompactSessionResultDto, CompactionTriggerKindDto, ContextPricingTierDto, ContextStatusDto,
    ContextUsageSourceDto, CustomConnectionDto, CustomPolicyRuleDto, DeleteProviderProfileInput,
    DeleteSessionAck, FlatModelPricingDto, ImageSourceDto, IpcError, IpcErrorCode,
    MetadataSourceDto, ModelOverrideDto, ModelPricingDto, ModelRefDto, PartialUsageDto,
    PlatformDto, PolicyEffectKindDto, ProtocolKindDto, ProviderPresetDto, ProviderPresetIdDto,
    ProviderProfileDto, ReasoningEffortDto, RefreshProviderModelsInput, RenameSessionInput,
    ResolveApprovalAck, ResolveApprovalInput, ResolvedModelMetaDto, RewindAffectedFileDto,
    RewindFileActionDto, RewindPreviewDto, RewindSessionInput, RewindSessionResultDto,
    RunFinishedOutcomeDto, RuntimeStatusDto, SaveProviderProfileInput, SaveSecurityPolicyInput,
    SecurityPolicyDto, SendMessageInput, SessionCompactionDto, SessionCostSummaryDto,
    SessionDetailDto, SessionIdInput, SessionSummaryDto, SetActiveModelInput,
    SetCompactionSettingsInput, SetMaxStepsInput, SetModelFavoriteInput, SetReasoningEffortInput,
    SetSessionWorkspaceInput, SetTerminalShellInput, StartRunAck, StopReasonDto,
    SyncProviderModelsInput, SyncProviderModelsResult, TerminalAttachInput, TerminalCloseInput,
    TerminalCommandStateDto, TerminalCreateInput, TerminalCwdTrustDto, TerminalRegistryEventDto,
    TerminalResizeInput, TerminalSessionDto, TerminalShellKindDto, TerminalShellOptionDto,
    TerminalShellPreferenceDto, TerminalShellSyntaxDto, TerminalShellsDto, TerminalSnapshotDto,
    TerminalStreamEventDto, TerminalWriteInput, TestProviderModelInput, TestProviderModelResult,
    TokenUsageDto, ToolCallStatusDto, ToolOutputChannelDto, ToolOutputDto, ToolResultContentDto,
    TraceStepDto, TraceStepStatusDto, TraceToolCallDto, WorkspaceBoundaryDto, project_agent_event,
    redact_sensitive_text, to_ipc_error,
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
    CONTROLLED_BUILTIN_TOOLS, PersistentPolicyConfig, load_policy_config_or_default,
    save_policy_config_atomic, validate_custom_policy_rule, validate_denied_path_patterns,
    validate_persistent_policy_config,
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
