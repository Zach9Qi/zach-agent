#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `agent-runtime`：无头对话运行时、审批会话记忆、工作区工具装配、终端编排与协议适配（见 ADR-0024 第 1 节、ADR-0028、ADR-0029 第 1 节）。
//!
//! 零桌面壳（`tauri`/`wry`/`tao`）、零系统钥匙串（`keyring`）与零 SQLite 生产依赖；
//! `Storage`、`CredentialStore` 与 `StreamSink` 均由调用方（Tauri 桌面壳、未来无头 CLI/Server 或测试）注入。

pub mod approval;
pub mod dto_convert;
pub mod runtime;
pub mod session_projection;
#[cfg(test)]
mod test_support;
pub mod workspace;

pub use runtime_config::{
    config_store, default_model, model_catalog, model_overrides, model_refs, policy_config,
    provider_config, provider_presets, settings_config,
};
pub use runtime_dto as dto;

pub use approval::{
    RuntimeTrustView, SessionTrust, SessionTrustDelta, WorkspaceRuntimeServices,
    WorkspaceToolsAndEngine, build_policy_config, build_tools_and_engine_with_runtime_services,
    build_workspace_tools_and_engine,
};
pub use runtime::{
    ChatRuntime, CompactSlotGuard, DATABASE_FILENAME, DEFAULT_MODEL_PROBE_TIMEOUT,
    DecodedRgbaImage, DeleteSlotGuard, InMemoryStorage, LiveModelProgressTracker,
    MAX_COMPACT_FOCUS_CHARS, MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER, RewindSlotGuard,
    RunRegistry, StreamSink, TerminalOrchestrator, TerminalRegistrySink, TerminalStreamSink,
    ToolOutputLineRedactor, TurnFileSnapshotHook, ValidatedImageBytes, WorkspaceSlotGuard,
    build_suggested_image_filename, finish_tool_output_redactor, intake_image_pathbufs,
    intake_image_paths, new_tool_output_line_redactor, sanitize_suggested_image_stem,
    to_anthropic_config, to_openai_chat_config, to_openai_responses_config,
};
pub use runtime_config::{
    AppSettingsConfig, CatalogIndex, CatalogModelSpec, ConfigPaths, CustomConnectionConfig,
    DEFAULT_PROTECTED_PATHS, DEFAULT_REASONING_EFFORT, FlatModelPricingConfig,
    MAX_MAX_OUTPUT_TOKENS, MAX_MAX_STEPS, MAX_MODEL_CONTEXT_WINDOW, MAX_MODEL_ID_CHARS,
    MAX_MODEL_MAX_OUTPUT_TOKENS, MAX_MODEL_PRICE_PER_MILLION, MAX_PRESET_SLUG_BYTES,
    MAX_RECENT_MODELS, MIN_MAX_OUTPUT_TOKENS, MIN_MAX_STEPS, MIN_MODEL_CONTEXT_WINDOW,
    MIN_MODEL_MAX_OUTPUT_TOKENS, ModelCatalog, ModelOverrideConfig, ModelRefConfig,
    NormalizedOrigin, OpenAiChatSystemRole, POLICY_CONFIG_FILENAME, PROVIDER_PRESETS,
    PROVIDERS_CONFIG_FILENAME, PersistentPolicyConfig, ProviderPresetSpec, ProviderProfileConfig,
    ProviderStoreConfig, ResolvedConnection, SETTINGS_CONFIG_FILENAME, WorkspaceTrustDelta,
    apply_default_model_to_store, calculate_step_cost_micro_usd, converge_model_refs,
    embedded_catalog, extract_normalized_origin, find_provider_preset,
    infer_openai_chat_system_role, is_valid_preset_slug, list_provider_preset_dtos,
    load_policy_config_or_default, load_provider_store_or_default, load_settings_config_or_default,
    normalize_trust_path_key, parse_embedded_catalog_strict, profile_credential_key,
    reconcile_store_after_profiles_change, record_recent_model, resolve_connection_spec,
    resolve_default_model, resolve_model_meta, resolve_models, save_policy_config_atomic,
    save_provider_store_atomic, save_settings_config_atomic, trust_paths_equivalent,
    validate_app_settings_config, validate_auto_compact_threshold_percent, validate_base_url,
    validate_custom_connection, validate_default_model_in_store, validate_default_preset_id,
    validate_max_output_tokens, validate_max_output_tokens_for_protocol, validate_max_steps,
    validate_model, validate_model_list, validate_model_override_dtos, validate_model_overrides,
    validate_persistent_policy_config, validate_profile_id, validate_profile_name,
    validate_protected_paths, validate_provider_profile, validate_provider_store_config,
    validate_single_model_override, validate_universal_reasoning_effort,
};
pub use runtime_dto::{
    AppInfo, ApprovalDecisionDto, ApprovalMode, ApprovalPrompt, AuthModeDto, CancelRunAck,
    CancelRunInput, ChatMessageDto, ChatMessageRoleDto, ChatStreamEnvelope, ChatStreamEvent,
    CommandPrefixRuleDto, CompactSessionInput, CompactSessionOutcomeDto, CompactSessionResultDto,
    CompactionTriggerKindDto, ContextPricingTierDto, ContextStatusDto, ContextTokenBreakdownDto,
    ContextUsageSourceDto, CopyImageInput, CustomConnectionDto, DefaultModelModeDto,
    DeleteProviderProfileInput, DeleteSessionAck, EffectivePromptPreviewDto,
    EffectiveSkillSummaryDto, ErrorCategoryDto, FlatModelPricingDto,
    GetEffectivePromptPreviewInput, GetPromptAssetsSnapshotInput, ImageAttachmentInput,
    ImageSourceDto, ImportSkillDirectoryInput, ImportSkillDirectoryResultDto, IpcError,
    IpcErrorCode, ListPresetsResultDto, ModelOverrideDto, ModelPricingDto, ModelRefDto,
    OpenPromptAssetsDirInput, PartialUsageDto, PathAccessKind, PickImageFilesInput,
    PickedImageFileDto, PickedImageFilesDto, PlatformDto, PresetAssetDto, PresetSummaryDto,
    ProfileAssetDto, PromptAssetDeleteInput, PromptAssetDirKind, PromptAssetSaveInput,
    PromptAssetScopeDto, PromptAssetsSnapshotDto, PromptDiagnosticDto, PromptDiagnosticSeverityDto,
    PromptLayerDto, PromptSegmentKindDto, PromptSegmentPreviewDto, PromptSettingsDto,
    PromptSourceDto, ProtocolKindDto, ProviderPresetDto, ProviderPresetIdDto, ProviderProfileDto,
    ProviderRecoveryActionDto, ReadImageFilesInput, ReasoningEffortDto, RefreshProviderModelsInput,
    RememberOption, RememberPayload, RememberScope, RenameSessionInput, ResolveApprovalAck,
    ResolveApprovalInput, ResolvedModelMetaDto, ResumeSessionInput, RetryResolutionDto,
    RevokeTrustTargetDto, RevokeWorkspaceTrustInput, RewindAffectedFileDto, RewindFileActionDto,
    RewindPreviewDto, RewindSessionInput, RewindSessionResultDto, RuleSummaryDto,
    RunFinishedOutcomeDto, RuntimeStatusDto, SaveImageAck, SaveImageInput,
    SaveProviderProfileInput, SaveSecurityPolicyInput, SecurityPolicyDto, SendMessageInput,
    SessionAttachmentDto, SessionCompactionDto, SessionCostSummaryDto, SessionDetailDto,
    SessionIdInput, SessionSummaryDto, SetActiveModelInput, SetCompactionSettingsInput,
    SetDefaultModelPolicyInput, SetDefaultReasoningEffortInput, SetMaxStepsInput,
    SetModelFavoriteInput, SetReasoningEffortInput, SetSessionApprovalModeInput,
    SetSessionPresetInput, SetSessionWorkspaceInput, SetTerminalShellInput,
    SetWorkspaceContentTrustInput, ShellKind, SkillContextModeDto, SkillInvocationModeDto,
    SkillSummaryDto, SkipRetryWaitAck, SkipRetryWaitInput, StartRunAck, StopReasonDto,
    SyncProviderModelsInput, SyncProviderModelsResult, SystemPromptBreakdownDto,
    TemplateArgSpecDto, TemplateSummaryDto, TerminalAttachInput, TerminalCloseInput,
    TerminalCommandStateDto, TerminalCreateInput, TerminalCwdTrustDto, TerminalRegistryEventDto,
    TerminalResizeInput, TerminalSessionDto, TerminalShellKindDto, TerminalShellOptionDto,
    TerminalShellPreferenceDto, TerminalShellSyntaxDto, TerminalShellsDto, TerminalSnapshotDto,
    TerminalStreamEventDto, TerminalWriteInput, TestProviderModelInput, TestProviderModelResult,
    TokenUsageDto, ToolCallStatusDto, ToolImageRefDto, ToolOutputChannelDto, ToolOutputDto,
    ToolResultContentDto, TraceAttemptDto, TraceAttemptStatusDto, TraceStepDto, TraceStepStatusDto,
    TraceToolCallDto, UpdatePromptSettingsInput, WorkspaceContentTrustDto, WorkspaceExtraDirDto,
    WorkspaceTrustEntryDto, project_agent_event, redact_sensitive_text, to_ipc_error,
};
pub use session_projection::{
    ResumableTurnCheckpoint, is_session_resumable, project_session_detail,
    project_session_detail_with_context, resolve_resumable_turn_checkpoint,
};
pub use workspace::validate_and_canonicalize_workspace_root;
