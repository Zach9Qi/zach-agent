//! 提示词资产管理入参校验、磁盘写删分发与 DTO 投影辅助。

use std::path::{Path, PathBuf};

use agent_core::ReasoningEffort;
use prompt_kit::{
    AssetSource, PresetSpec, PromptTemplate, RuleDocument, SavePresetInput, SaveProfileInput,
    SaveRuleInput, SaveTemplateInput, SkillContextMode, SkillInvocationMode, SkillSpec,
    TemplateArgSpec, clear_profile, delete_preset, delete_rule, delete_skill, delete_template,
    save_preset, save_profile, save_rule, save_template,
};

use crate::dto::{
    IpcError, PresetAssetDto, PromptAssetDeleteInput, PromptAssetSaveInput, PromptAssetScopeDto,
    ReasoningEffortDto, RuleSummaryDto, SkillContextModeDto, SkillInvocationModeDto,
    SkillSummaryDto, TemplateArgSpecDto, TemplateSummaryDto,
};

use super::{asset_source_to_scope, map_prompt_asset_error};

fn ensure_no_nul(text: &str, field: &str) -> Result<(), IpcError> {
    if text.contains('\0') {
        return Err(IpcError::invalid_input(format!("{field} 不能包含空字符")));
    }
    Ok(())
}

fn ensure_single_line_safe(text: &str, field: &str) -> Result<(), IpcError> {
    if text.contains('\0') || text.chars().any(char::is_control) {
        return Err(IpcError::invalid_input(format!(
            "{field} 不能包含空字符或控制字符"
        )));
    }
    Ok(())
}

fn ensure_deletable_scope(scope: Option<PromptAssetScopeDto>) -> Result<(), IpcError> {
    if matches!(scope, Some(s) if s != PromptAssetScopeDto::Global) {
        return Err(IpcError::invalid_input(
            "仅允许删除用户全局资产，内置、工作区与能力包只读资产禁止删除",
        ));
    }
    Ok(())
}

pub(super) fn validate_raw_source_dir(raw: &str) -> Result<PathBuf, IpcError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input(
            "sourceDir 不能为空或包含空字符/控制字符",
        ));
    }
    let verbatim_drive = trimmed.strip_prefix(r"\\?\").is_some_and(|rest| {
        let bytes = rest.as_bytes();
        bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
    });
    if trimmed.starts_with(r"\\.\")
        || trimmed.starts_with("//./")
        || trimmed.starts_with(r"\??\")
        || trimmed.starts_with(r"\\?\UNC\")
        || trimmed.starts_with(r"\\?\unc\")
        || (trimmed.starts_with(r"\\") && !verbatim_drive)
        || trimmed.starts_with("//")
    {
        return Err(IpcError::invalid_input(
            "sourceDir 不支持 UNC 或设备命名空间路径",
        ));
    }
    #[cfg(windows)]
    if trimmed.starts_with('\\') && !verbatim_drive {
        return Err(IpcError::invalid_input(
            "sourceDir 不支持单反斜杠根相对路径",
        ));
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err(IpcError::invalid_input("sourceDir 必须是绝对目录路径"));
    }
    Ok(path.to_path_buf())
}

pub(super) fn map_dir_ensure_error(reason: String) -> IpcError {
    if reason.contains("符号链接")
        || reason.contains("目录联接")
        || reason.contains("路径漂移")
        || reason.contains("穿越")
        || reason.contains("不是目录")
        || reason.contains("不是真实目录")
        || reason.contains("相对路径")
        || reason.contains("空")
        || reason.contains("非法")
    {
        IpcError::invalid_input(reason)
    } else {
        IpcError::internal_error(reason)
    }
}

pub(super) fn validate_save_input(input: &PromptAssetSaveInput) -> Result<(), IpcError> {
    match input {
        PromptAssetSaveInput::Profile { body, .. } => ensure_no_nul(body, "body"),
        PromptAssetSaveInput::Preset {
            name,
            description,
            body,
            default_model,
            allowed_tools,
            allowed_skills,
            ..
        } => {
            ensure_single_line_safe(name, "name")?;
            ensure_no_nul(description, "description")?;
            ensure_no_nul(body, "body")?;
            if let Some(model) = default_model {
                ensure_single_line_safe(model, "defaultModel")?;
            }
            for item in allowed_tools.iter().flatten() {
                ensure_single_line_safe(item, "allowedTools")?;
            }
            for item in allowed_skills.iter().flatten() {
                ensure_single_line_safe(item, "allowedSkills")?;
            }
            Ok(())
        }
        PromptAssetSaveInput::Rule {
            title,
            description,
            paths,
            body,
            ..
        } => {
            ensure_single_line_safe(title, "title")?;
            ensure_no_nul(description, "description")?;
            ensure_no_nul(body, "body")?;
            for pat in paths {
                ensure_single_line_safe(pat, "paths")?;
            }
            Ok(())
        }
        PromptAssetSaveInput::Template {
            title,
            description,
            args,
            body,
            ..
        } => {
            ensure_single_line_safe(title, "title")?;
            ensure_no_nul(description, "description")?;
            ensure_no_nul(body, "body")?;
            for arg in args {
                ensure_single_line_safe(&arg.name, "args.name")?;
                if let Some(label) = &arg.label {
                    ensure_single_line_safe(label, "args.label")?;
                }
                if let Some(desc) = &arg.description {
                    ensure_no_nul(desc, "args.description")?;
                }
                if let Some(def) = &arg.default_value {
                    ensure_no_nul(def, "args.defaultValue")?;
                }
            }
            Ok(())
        }
    }
}

pub(super) fn apply_save_to_disk(
    config_dir: &Path,
    input: PromptAssetSaveInput,
) -> Result<(), IpcError> {
    match input {
        PromptAssetSaveInput::Profile { enabled, body } => {
            save_profile(config_dir, &SaveProfileInput { enabled, body })
                .map(|_| ())
                .map_err(map_prompt_asset_error)
        }
        PromptAssetSaveInput::Preset {
            id,
            name,
            description,
            enabled,
            body,
            default_model,
            default_reasoning_effort,
            default_approval_mode,
            allowed_tools,
            allowed_skills,
        } => save_preset(
            config_dir,
            &SavePresetInput {
                id,
                name,
                description,
                enabled,
                body,
                default_model,
                default_reasoning_effort: default_reasoning_effort.map(ReasoningEffort::from),
                default_approval_mode,
                allowed_tools,
                allowed_skills,
            },
        )
        .map(|_| ())
        .map_err(map_prompt_asset_error),
        PromptAssetSaveInput::Rule {
            id,
            title,
            description,
            enabled,
            paths,
            body,
        } => save_rule(
            config_dir,
            &SaveRuleInput {
                id,
                title,
                description,
                enabled,
                paths,
                body,
            },
        )
        .map(|_| ())
        .map_err(map_prompt_asset_error),
        PromptAssetSaveInput::Template {
            id,
            title,
            description,
            args,
            body,
        } => save_template(
            config_dir,
            &SaveTemplateInput {
                id,
                title,
                description,
                args: args
                    .into_iter()
                    .map(|a| TemplateArgSpec {
                        name: a.name,
                        label: a.label,
                        description: a.description,
                        default_value: a.default_value,
                        required: a.required,
                    })
                    .collect(),
                body,
            },
        )
        .map(|_| ())
        .map_err(map_prompt_asset_error),
    }
}

pub(super) fn apply_delete_to_disk(
    config_dir: &Path,
    input: PromptAssetDeleteInput,
) -> Result<(), IpcError> {
    match input {
        PromptAssetDeleteInput::Profile {} => clear_profile(config_dir)
            .map(|_| ())
            .map_err(map_prompt_asset_error),
        PromptAssetDeleteInput::Preset { id, scope } => {
            ensure_deletable_scope(scope)?;
            delete_preset(config_dir, &id)
                .map(|_| ())
                .map_err(map_prompt_asset_error)
        }
        PromptAssetDeleteInput::Rule { id, scope } => {
            ensure_deletable_scope(scope)?;
            delete_rule(config_dir, &id)
                .map(|_| ())
                .map_err(map_prompt_asset_error)
        }
        PromptAssetDeleteInput::Skill { id, scope } => {
            ensure_deletable_scope(scope)?;
            delete_skill(config_dir, &id)
                .map(|_| ())
                .map_err(map_prompt_asset_error)
        }
        PromptAssetDeleteInput::Template { id, scope } => {
            ensure_deletable_scope(scope)?;
            delete_template(config_dir, &id)
                .map(|_| ())
                .map_err(map_prompt_asset_error)
        }
    }
}

pub(super) fn preset_to_asset_dto(spec: PresetSpec) -> PresetAssetDto {
    PresetAssetDto {
        id: spec.id,
        name: spec.name,
        description: spec.description,
        scope: asset_source_to_scope(spec.source),
        readonly: spec.readonly,
        enabled: spec.enabled,
        body: spec.body,
        source_path: spec.source_path,
        default_model: spec.default_model,
        default_reasoning_effort: spec.default_reasoning_effort.map(ReasoningEffortDto::from),
        default_approval_mode: spec.default_approval_mode,
        allowed_tools: spec.allowed_tools,
        allowed_skills: spec.allowed_skills,
    }
}

pub(super) fn rule_to_summary_dto(doc: RuleDocument) -> RuleSummaryDto {
    let readonly = !matches!(doc.source, AssetSource::UserGlobal);
    RuleSummaryDto {
        id: doc.id,
        title: doc.title,
        description: doc.description,
        enabled: doc.enabled,
        scope: asset_source_to_scope(doc.source),
        readonly,
        source_path: doc.source_path,
        paths: doc.paths,
        body: doc.body,
    }
}

pub(super) fn skill_to_summary_dto(spec: SkillSpec, available_tools: &[String]) -> SkillSummaryDto {
    let missing_tools = spec
        .required_tools
        .iter()
        .filter(|req| !available_tools.iter().any(|avail| avail == *req))
        .cloned()
        .collect();
    SkillSummaryDto {
        id: spec.id,
        name: spec.name,
        display_name: spec.display_name,
        description: spec.description,
        scope: asset_source_to_scope(spec.source),
        readonly: spec.readonly,
        source_path: spec.source_path,
        compatibility: spec.compatibility,
        icon: spec.icon,
        domains: spec.domains,
        invocation: match spec.invocation {
            SkillInvocationMode::Auto => SkillInvocationModeDto::Auto,
            SkillInvocationMode::ManualOnly => SkillInvocationModeDto::ManualOnly,
        },
        required_tools: spec.required_tools,
        restricted_tools: spec.restricted_tools,
        missing_tools,
        context_mode: match spec.context_mode {
            SkillContextMode::Inline => SkillContextModeDto::Inline,
            SkillContextMode::Fork => SkillContextModeDto::Fork,
        },
    }
}

pub(super) fn template_to_summary_dto(tpl: PromptTemplate) -> TemplateSummaryDto {
    TemplateSummaryDto {
        id: tpl.id,
        title: tpl.title,
        description: tpl.description,
        scope: asset_source_to_scope(tpl.source),
        readonly: tpl.readonly,
        source_path: tpl.source_path,
        args: tpl
            .args
            .into_iter()
            .map(|a| TemplateArgSpecDto {
                name: a.name,
                label: a.label,
                description: a.description,
                default_value: a.default_value,
                required: a.required,
            })
            .collect(),
        body: tpl.body,
    }
}
