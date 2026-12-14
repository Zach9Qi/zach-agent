//! 提示词编译、共享工具集收窄、角色预设切换、生效预览与资产管理（ADR-0032 第 2、3、5 节）。

mod assets;
mod assets_io;
mod compile;

use agent_core::{
    ApprovalMode, ProtocolKind, compute_context_fingerprint, validate_optional_preset_id,
};
use prompt_kit::{
    AssetSource, DiagnosticSeverity, PresetSpec, PromptAssetError, PromptDiagnostic,
    discover_presets,
};

use crate::dto::{
    EffectivePromptPreviewDto, GetEffectivePromptPreviewInput, IpcError, ListPresetsResultDto,
    PresetSummaryDto, PromptAssetScopeDto, PromptDiagnosticDto, PromptDiagnosticSeverityDto,
    ReasoningEffortDto, SessionSummaryDto, SetSessionPresetInput, redact_sensitive_text,
    to_ipc_error,
};
use crate::policy_config::PersistentPolicyConfig;
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::ChatRuntime;
use super::context_support::resolve_active_profile_and_model_from_store;

use compile::build_effective_prompt_preview_dto;
pub(super) use compile::{ActiveSkillSessionSource, CompiledToolsetBundle};

struct PreviewTargetContext {
    requested_preset_id: Option<String>,
    canonical_workspace: Option<String>,
    approval_mode: ApprovalMode,
}

pub(super) fn normalize_optional_preset_id(raw: Option<&str>) -> Result<Option<String>, IpcError> {
    validate_optional_preset_id(raw).map_err(|err| to_ipc_error(&err))?;
    match raw {
        None => Ok(None),
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.contains('/') || trimmed.contains('\\') {
                return Err(IpcError::invalid_input("presetId 不能包含路径分隔符"));
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

pub(super) fn map_prompt_asset_error(err: PromptAssetError) -> IpcError {
    match err {
        PromptAssetError::Conflict(msg) => IpcError::conflict(msg),
        PromptAssetError::InvalidInput(msg)
        | PromptAssetError::NotFound(msg)
        | PromptAssetError::SecurityViolation(msg)
        | PromptAssetError::LimitExceeded(msg) => IpcError::invalid_input(msg),
        PromptAssetError::Io(msg) => IpcError::internal_error(msg),
    }
}

pub(super) fn asset_source_to_scope(source: AssetSource) -> PromptAssetScopeDto {
    match source {
        AssetSource::Builtin => PromptAssetScopeDto::Builtin,
        AssetSource::UserGlobal => PromptAssetScopeDto::Global,
        AssetSource::Workspace => PromptAssetScopeDto::Workspace,
        AssetSource::CapabilityPack { .. } => PromptAssetScopeDto::CapabilityPack,
    }
}

pub(super) fn preset_spec_to_dto(spec: PresetSpec) -> PresetSummaryDto {
    PresetSummaryDto {
        id: spec.id,
        name: spec.name,
        description: spec.description,
        scope: asset_source_to_scope(spec.source),
        readonly: spec.readonly,
        default_model: spec.default_model,
        default_reasoning_effort: spec.default_reasoning_effort.map(ReasoningEffortDto::from),
        default_approval_mode: spec.default_approval_mode,
        allowed_tools: spec.allowed_tools,
        allowed_skills: spec.allowed_skills,
    }
}

pub(super) fn diagnostic_to_dto(diag: PromptDiagnostic) -> PromptDiagnosticDto {
    let severity = match diag.severity {
        DiagnosticSeverity::Info => PromptDiagnosticSeverityDto::Info,
        DiagnosticSeverity::Warning => PromptDiagnosticSeverityDto::Warning,
        DiagnosticSeverity::Error => PromptDiagnosticSeverityDto::Error,
    };
    PromptDiagnosticDto {
        code: diag.code,
        severity,
        message: redact_sensitive_text(&diag.message),
        source_path: diag.source_path,
        original_bytes: diag.original_bytes,
        kept_bytes: diag.kept_bytes,
    }
}

impl ChatRuntime {
    /// 列出全部已启用的角色预设及当前全局默认预设 ID。
    #[must_use]
    pub fn list_presets(&self) -> ListPresetsResultDto {
        let settings = self.config.settings_snapshot();
        let report = discover_presets(Some(self.config.config_dir()));
        let presets = report
            .presets
            .into_iter()
            .filter(|preset| preset.enabled)
            .map(preset_spec_to_dto)
            .collect();
        ListPresetsResultDto {
            default_preset_id: settings.default_preset_id,
            presets,
        }
    }

    /// 切换空/闲置会话的角色预设（传入 `None` 清空回通用 L0）；运行中会话拒绝变更。
    pub async fn set_session_preset(
        &self,
        input: SetSessionPresetInput,
    ) -> Result<SessionSummaryDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let normalized = normalize_optional_preset_id(input.preset_id.as_deref())?;
        let _guard = self
            .sessions
            .runs()
            .try_acquire_preset_update(&input.session_id)?;
        if let Some(ref target_id) = normalized {
            let report = discover_presets(Some(self.config.config_dir()));
            if !report
                .presets
                .iter()
                .any(|preset| preset.enabled && preset.id == *target_id)
            {
                return Err(IpcError::invalid_input(format!(
                    "角色预设 `{target_id}` 不存在或未启用"
                )));
            }
        }
        let Some(updated) = self
            .sessions
            .storage()
            .update_session_preset(&input.session_id, normalized.as_deref())
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };
        let cost = self
            .sessions
            .storage()
            .load_session_cost_micro_usd(&updated.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(SessionSummaryDto::from_record_with_cost(
            updated, false, cost,
        ))
    }

    /// 只读计算会话或草稿上下文的生效提示词分段、来源清单、按层估算 Token、收窄后工具集与全部诊断。
    pub async fn get_effective_prompt_preview(
        &self,
        input: GetEffectivePromptPreviewInput,
    ) -> Result<EffectivePromptPreviewDto, IpcError> {
        let policy = self.config.policy_snapshot();
        let settings = self.config.settings_snapshot();
        let providers = self.config.providers_snapshot();

        let target = self.resolve_preview_target(input, &policy).await?;
        let snapshot = self
            .compile_read_only_prompt_and_tools(
                target.requested_preset_id.as_deref(),
                target.canonical_workspace.as_deref(),
                target.approval_mode,
                &policy,
                settings.external_instructions_enabled,
                settings.terminal_shell,
            )
            .await;

        let context_fingerprint = resolve_active_profile_and_model_from_store(&providers)
            .ok()
            .map(|active| {
                let protocol: ProtocolKind = active.active_connection.protocol.into();
                compute_context_fingerprint(
                    protocol,
                    Some(&snapshot.compiled.system),
                    &snapshot.tools,
                )
            });

        Ok(build_effective_prompt_preview_dto(
            snapshot,
            target.approval_mode,
            context_fingerprint,
        ))
    }

    async fn resolve_preview_target(
        &self,
        input: GetEffectivePromptPreviewInput,
        policy: &PersistentPolicyConfig,
    ) -> Result<PreviewTargetContext, IpcError> {
        if let Some(session_id) = input.session_id {
            if session_id.trim().is_empty() {
                return Err(IpcError::invalid_input("sessionId 不能为空白"));
            }
            if input.preset_id.is_some()
                || input.workspace_root.is_some()
                || input.approval_mode.is_some()
            {
                return Err(IpcError::invalid_input(
                    "传入 sessionId 预览已有会话时不能同时传入 presetId/workspaceRoot/approvalMode",
                ));
            }
            let Some(session) = self
                .sessions
                .storage()
                .get_session(&session_id)
                .await
                .map_err(|err| to_ipc_error(&err))?
            else {
                return Err(IpcError::invalid_input(format!(
                    "会话 `{session_id}` 不存在"
                )));
            };
            let canonical_workspace = session
                .workspace_root
                .as_deref()
                .and_then(|raw| validate_and_canonicalize_workspace_root(raw).ok());
            return Ok(PreviewTargetContext {
                requested_preset_id: session.preset_id,
                canonical_workspace,
                approval_mode: session.approval_mode,
            });
        }

        let requested_preset_id = normalize_optional_preset_id(input.preset_id.as_deref())?;
        let canonical_workspace = input
            .workspace_root
            .as_deref()
            .map(validate_and_canonicalize_workspace_root)
            .transpose()?;
        Ok(PreviewTargetContext {
            requested_preset_id,
            canonical_workspace,
            approval_mode: input.approval_mode.unwrap_or(policy.default_mode),
        })
    }
}
