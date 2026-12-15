#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `runtime-dto`：跨端 IPC 传输 DTO、事件脱敏投影与结构化错误底座（契约见 ADR-0010 第 2 节、ADR-0028 第 4～6 节、ADR-0029 第 1 节）。
//!
//! 生产依赖严格限定为 `agent-core`、`security-redact`、`serde`、`serde_json`，
//! 零网络、零异步运行时、零协议适配器、零命令/终端/审批/工具/存储/桌面壳依赖。

mod approval;
mod attachments;
mod common;
mod compaction;
mod model_catalog;
mod policy;
mod prompts;
mod provider;
mod session;
mod stream;
mod terminal;
mod trace;
#[cfg(feature = "ts-export")]
mod ts_export;

pub use approval::{
    ApprovalDecisionDto, ApprovalMode, ApprovalPrompt, PathAccessKind, RememberOption,
    RememberPayload, RememberScope, ResolveApprovalAck, ResolveApprovalInput, ShellKind,
};
pub use attachments::{
    CopyImageInput, ImageAttachmentInput, PickImageFilesInput, PickedImageFileDto,
    PickedImageFilesDto, ReadImageFilesInput, SaveImageAck, SaveImageInput, SessionAttachmentDto,
};
pub use common::{
    AppInfo, ErrorCategoryDto, IpcError, IpcErrorCode, PlatformDto, non_blank_model,
    redact_sensitive_text, to_ipc_error,
};
pub use compaction::{
    CompactSessionInput, CompactSessionOutcomeDto, CompactSessionResultDto,
    CompactionTriggerKindDto, ContextStatusDto, ContextTokenBreakdownDto, ContextUsageSourceDto,
    SessionCompactionDto,
};
pub use model_catalog::{
    ContextPricingTierDto, FlatModelPricingDto, ModelOverrideDto, ModelPricingDto,
    ResolvedModelMetaDto,
};
pub use policy::{
    CommandPrefixRuleDto, RevokeTrustTargetDto, RevokeWorkspaceTrustInput, SaveSecurityPolicyInput,
    SecurityPolicyDto, SetWorkspaceContentTrustInput, WorkspaceContentTrustDto,
    WorkspaceExtraDirDto, WorkspaceTrustEntryDto,
};
pub use prompts::{
    EffectivePromptPreviewDto, EffectiveSkillSummaryDto, GetEffectivePromptPreviewInput,
    GetPromptAssetsSnapshotInput, ImportSkillDirectoryInput, ImportSkillDirectoryResultDto,
    ListPresetsResultDto, OpenPromptAssetsDirInput, PresetAssetDto, PresetSummaryDto,
    ProfileAssetDto, PromptAssetDeleteInput, PromptAssetDirKind, PromptAssetSaveInput,
    PromptAssetScopeDto, PromptAssetsSnapshotDto, PromptDiagnosticDto, PromptDiagnosticSeverityDto,
    PromptLayerDto, PromptSegmentKindDto, PromptSegmentPreviewDto, PromptSettingsDto,
    PromptSourceDto, RuleSummaryDto, SetSessionPresetInput, SkillContextModeDto,
    SkillInvocationModeDto, SkillSummaryDto, SystemPromptBreakdownDto, TemplateArgSpecDto,
    TemplateSummaryDto, UpdatePromptSettingsInput,
};
pub use provider::{
    AuthModeDto, CustomConnectionDto, DefaultModelModeDto, DeleteProviderProfileInput, ModelRefDto,
    ProtocolKindDto, ProviderPresetDto, ProviderPresetIdDto, ProviderProfileDto,
    ReasoningEffortDto, RefreshProviderModelsInput, RuntimeStatusDto, SaveProviderProfileInput,
    SetActiveModelInput, SetCompactionSettingsInput, SetDefaultModelPolicyInput,
    SetDefaultReasoningEffortInput, SetMaxStepsInput, SetModelFavoriteInput,
    SetReasoningEffortInput, SyncProviderModelsInput, SyncProviderModelsResult,
    TestProviderModelInput, TestProviderModelResult,
};
pub use session::{
    CancelRunAck, CancelRunInput, ChatMessageDto, ChatMessageRoleDto, DeleteSessionAck,
    RenameSessionInput, ResumeSessionInput, RewindAffectedFileDto, RewindFileActionDto,
    RewindPreviewDto, RewindSessionInput, RewindSessionResultDto, RunFinishedOutcomeDto,
    SendMessageInput, SessionCostSummaryDto, SessionDetailDto, SessionIdInput, SessionSummaryDto,
    SetSessionApprovalModeInput, SetSessionWorkspaceInput, SkipRetryWaitAck, SkipRetryWaitInput,
    StartRunAck, TokenUsageDto,
};
pub use stream::{
    ChatStreamEnvelope, ChatStreamEvent, PartialUsageDto, ProviderRecoveryActionDto,
    RetryResolutionDto, ToolOutputChannelDto, project_agent_event, project_message_start_usage,
    project_partial_usage,
};
pub use terminal::{
    SetTerminalShellInput, TerminalAttachInput, TerminalCloseInput, TerminalCommandStateDto,
    TerminalCreateInput, TerminalCwdTrustDto, TerminalRegistryEventDto, TerminalResizeInput,
    TerminalSessionDto, TerminalShellKindDto, TerminalShellOptionDto, TerminalShellPreferenceDto,
    TerminalShellSyntaxDto, TerminalShellsDto, TerminalSnapshotDto, TerminalStreamEventDto,
    TerminalWriteInput,
};
pub use trace::{
    ImageSourceDto, StopReasonDto, ToolCallStatusDto, ToolImageRefDto, ToolOutputDto,
    ToolResultContentDto, TraceAttemptDto, TraceAttemptStatusDto, TraceStepDto, TraceStepStatusDto,
    TraceToolCallDto,
};
