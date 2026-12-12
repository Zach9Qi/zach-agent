//! IPC 传输 DTO、事件脱敏投影与结构化错误映射（契约见 ADR-0010 第 2 节、ADR-0028 第 4～6 节）。

mod approval;
mod common;
mod compaction;
mod model_catalog;
mod policy;
mod provider;
mod session;
mod stream;
mod terminal;

pub use approval::{
    ApprovalDecisionDto, ApprovalMode, ApprovalPrompt, PathAccessKind, RememberOption,
    RememberPayload, RememberScope, ResolveApprovalAck, ResolveApprovalInput, ShellKind,
};
pub(crate) use common::non_blank_model;
pub use common::{
    AppInfo, IpcError, IpcErrorCode, PlatformDto, redact_sensitive_text, to_ipc_error,
};
pub use compaction::{
    CompactSessionInput, CompactSessionOutcomeDto, CompactSessionResultDto,
    CompactionTriggerKindDto, ContextStatusDto, ContextUsageSourceDto, SessionCompactionDto,
};
pub use model_catalog::{
    ContextPricingTierDto, FlatModelPricingDto, MetadataSourceDto, ModelOverrideDto,
    ModelPricingDto, ResolvedModelMetaDto,
};
pub use policy::{
    CommandPrefixRuleDto, RevokeTrustTargetDto, RevokeWorkspaceTrustInput, SaveSecurityPolicyInput,
    SecurityPolicyDto, WorkspaceExtraDirDto, WorkspaceTrustEntryDto,
};
pub use provider::{
    AuthModeDto, CustomConnectionDto, DeleteProviderProfileInput, ModelRefDto, ProtocolKindDto,
    ProviderPresetDto, ProviderPresetIdDto, ProviderProfileDto, ReasoningEffortDto,
    RefreshProviderModelsInput, RuntimeStatusDto, SaveProviderProfileInput, SetActiveModelInput,
    SetCompactionSettingsInput, SetMaxStepsInput, SetModelFavoriteInput, SetReasoningEffortInput,
    SyncProviderModelsInput, SyncProviderModelsResult, TestProviderModelInput,
    TestProviderModelResult,
};
pub use session::{
    CancelRunAck, CancelRunInput, ChatMessageDto, ChatMessageRoleDto, DeleteSessionAck,
    ImageSourceDto, RenameSessionInput, RewindAffectedFileDto, RewindFileActionDto,
    RewindPreviewDto, RewindSessionInput, RewindSessionResultDto, RunFinishedOutcomeDto,
    SendMessageInput, SessionCostSummaryDto, SessionDetailDto, SessionIdInput, SessionSummaryDto,
    SetSessionApprovalModeInput, SetSessionWorkspaceInput, StartRunAck, StopReasonDto,
    TokenUsageDto, ToolCallStatusDto, ToolOutputDto, ToolResultContentDto, TraceStepDto,
    TraceStepStatusDto, TraceToolCallDto,
};
pub use stream::{
    ChatStreamEnvelope, ChatStreamEvent, PartialUsageDto, ToolOutputChannelDto, project_agent_event,
};
pub(crate) use stream::{project_message_start_usage, project_partial_usage};
pub use terminal::{
    SetTerminalShellInput, TerminalAttachInput, TerminalCloseInput, TerminalCommandStateDto,
    TerminalCreateInput, TerminalCwdTrustDto, TerminalRegistryEventDto, TerminalResizeInput,
    TerminalSessionDto, TerminalShellKindDto, TerminalShellOptionDto, TerminalShellPreferenceDto,
    TerminalShellSyntaxDto, TerminalShellsDto, TerminalSnapshotDto, TerminalStreamEventDto,
    TerminalWriteInput,
};
