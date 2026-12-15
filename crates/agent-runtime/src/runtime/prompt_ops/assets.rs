//! 提示词资产管理快照、原子 CRUD、技能目录安全导入、提示词设置更新与受控目录解析（ADR-0032 第 5 节）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use approval_policy::NoopTrustLookup;
use prompt_kit::{
    GLOBAL_RULES_BUDGET_BYTES, ImportSkillOptions, SINGLE_RULE_BUDGET_BYTES,
    WORKSPACE_RULES_BUDGET_BYTES, apply_profile_budget, apply_rule_layer_budget,
    discover_global_rules, discover_presets, discover_profile, discover_skills, discover_templates,
    discover_workspace_rules, import_skill_directory,
};
use workspace_sandbox::ensure_safe_directory;

use crate::approval::{WorkspaceRuntimeServices, build_tools_and_engine_with_runtime_services};
use crate::dto::{
    GetPromptAssetsSnapshotInput, ImportSkillDirectoryInput, ImportSkillDirectoryResultDto,
    IpcError, ProfileAssetDto, PromptAssetDeleteInput, PromptAssetDirKind, PromptAssetSaveInput,
    PromptAssetsSnapshotDto, PromptSettingsDto, RuleSummaryDto, TerminalShellPreferenceDto,
    UpdatePromptSettingsInput,
};
use crate::policy_config::PersistentPolicyConfig;
use crate::settings_config::{
    AppSettingsConfig, validate_app_settings_config, validate_default_preset_id,
};
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::super::ChatRuntime;
use super::assets_io::{
    apply_delete_to_disk, apply_save_to_disk, map_dir_ensure_error, preset_to_asset_dto,
    rule_to_summary_dto, skill_to_summary_dto, template_to_summary_dto, validate_raw_source_dir,
    validate_save_input,
};
use super::{diagnostic_to_dto, map_prompt_asset_error, normalize_optional_preset_id};

fn collect_prompt_assets_snapshot(
    config_dir: &Path,
    canonical_workspace: Option<String>,
    workspace_trusted: bool,
    settings: &AppSettingsConfig,
    available_tools: &[String],
) -> PromptAssetsSnapshotDto {
    let mut diagnostics = Vec::new();

    let profile_report = discover_profile(Some(config_dir));
    diagnostics.extend(profile_report.diagnostics);
    let profile = profile_report.profile.map(|doc| {
        let (_kept, prof_diags) = apply_profile_budget(doc.clone(), SINGLE_RULE_BUDGET_BYTES);
        diagnostics.extend(prof_diags);
        ProfileAssetDto {
            enabled: doc.enabled,
            body: doc.body,
            source_path: doc.source_path,
        }
    });

    let presets_report = discover_presets(Some(config_dir));
    diagnostics.extend(presets_report.diagnostics);
    let presets = presets_report
        .presets
        .into_iter()
        .map(preset_to_asset_dto)
        .collect();

    let global_rules_report = discover_global_rules(Some(config_dir));
    diagnostics.extend(global_rules_report.diagnostics);
    let (_kept_global, global_budget_diags) = apply_rule_layer_budget(
        global_rules_report.rules.clone(),
        SINGLE_RULE_BUDGET_BYTES,
        GLOBAL_RULES_BUDGET_BYTES,
        "全局规则",
    );
    diagnostics.extend(global_budget_diags);
    let mut rules: Vec<RuleSummaryDto> = global_rules_report
        .rules
        .into_iter()
        .map(rule_to_summary_dto)
        .collect();

    let ws_path = canonical_workspace
        .as_deref()
        .filter(|_| workspace_trusted)
        .map(Path::new);
    if let Some(ws) = ws_path {
        let ws_rules_report =
            discover_workspace_rules(Some(ws), true, settings.external_instructions_enabled);
        diagnostics.extend(ws_rules_report.diagnostics);
        let (_kept_ws, ws_budget_diags) = apply_rule_layer_budget(
            ws_rules_report.rules.clone(),
            SINGLE_RULE_BUDGET_BYTES,
            WORKSPACE_RULES_BUDGET_BYTES,
            "工作区规则",
        );
        diagnostics.extend(ws_budget_diags);
        rules.extend(ws_rules_report.rules.into_iter().map(rule_to_summary_dto));
    }

    let skills_report = discover_skills(Some(config_dir), ws_path, workspace_trusted);
    diagnostics.extend(skills_report.diagnostics);
    let skills = skills_report
        .skills
        .into_iter()
        .map(|spec| skill_to_summary_dto(spec, available_tools))
        .collect();

    let templates_report = discover_templates(Some(config_dir), ws_path, workspace_trusted);
    diagnostics.extend(templates_report.diagnostics);
    let templates = templates_report
        .templates
        .into_iter()
        .map(template_to_summary_dto)
        .collect();

    PromptAssetsSnapshotDto {
        workspace_root: canonical_workspace,
        workspace_trusted,
        settings: PromptSettingsDto {
            default_preset_id: settings.default_preset_id.clone(),
            external_instructions_enabled: settings.external_instructions_enabled,
            extended_prompt_cache_ttl: settings.extended_prompt_cache_ttl,
        },
        profile,
        presets,
        rules,
        skills,
        templates,
        diagnostics: diagnostics.into_iter().map(diagnostic_to_dto).collect(),
    }
}

impl ChatRuntime {
    async fn compute_available_tools(
        &self,
        canonical_workspace: Option<&str>,
        policy: &PersistentPolicyConfig,
        terminal_shell: Option<TerminalShellPreferenceDto>,
    ) -> Result<Vec<String>, IpcError> {
        let shell = self
            .terminals
            .resolve_turn_shell_snapshot(terminal_shell)
            .await
            .ok()
            .flatten();
        let (tools, _engine) = build_tools_and_engine_with_runtime_services(
            canonical_workspace,
            policy.default_mode,
            policy,
            Arc::new(NoopTrustLookup),
            self.orchestrator.tools(),
            shell.as_ref(),
            WorkspaceRuntimeServices {
                pty_manager: Some(Arc::clone(self.terminals.pty())),
                ..WorkspaceRuntimeServices::default()
            },
        )?;
        Ok(tools.into_iter().map(|t| t.definition().name).collect())
    }

    /// 1. 返回用户全局与（若传入且在 `policy.json` 中为 `Trusted`）空间级全部提示词资产、设置与诊断快照。
    pub async fn get_prompt_assets_snapshot(
        &self,
        input: GetPromptAssetsSnapshotInput,
    ) -> Result<PromptAssetsSnapshotDto, IpcError> {
        let policy = self.config.policy_snapshot();
        let settings = self.config.settings_snapshot();
        let canonical_workspace = input
            .workspace_root
            .as_deref()
            .map(validate_and_canonicalize_workspace_root)
            .transpose()?;
        let workspace_trusted = canonical_workspace
            .as_deref()
            .is_some_and(|ws| policy.is_workspace_content_trusted(ws));
        let available_tools = self
            .compute_available_tools(
                canonical_workspace.as_deref(),
                &policy,
                settings.terminal_shell,
            )
            .await?;

        let _assets_guard = self.config.lock_prompt_assets_write().await;
        let config_dir = self.config.config_dir().to_path_buf();
        let settings_latest = self.config.settings_snapshot();
        tokio::task::spawn_blocking(move || {
            collect_prompt_assets_snapshot(
                &config_dir,
                canonical_workspace,
                workspace_trusted,
                &settings_latest,
                &available_tools,
            )
        })
        .await
        .map_err(|_| IpcError::internal_error("读取提示词资产快照后台任务异常终止"))
    }

    async fn clear_dangling_default_preset_if_matches(
        &self,
        settings_guard: &tokio::sync::MutexGuard<'_, ()>,
        target_preset_id: &str,
    ) -> Result<(), IpcError> {
        let mut next_settings = self.config.settings_snapshot();
        if next_settings.default_preset_id.as_deref() != Some(target_preset_id) {
            return Ok(());
        }
        next_settings.default_preset_id = None;
        let validated = validate_app_settings_config(&next_settings)?;
        self.config
            .persist_settings(settings_guard, validated)
            .await
    }

    async fn run_asset_mutation_with_snapshot<F>(
        &self,
        cleared_preset_id: Option<String>,
        mutate: F,
    ) -> Result<PromptAssetsSnapshotDto, IpcError>
    where
        F: FnOnce(&Path) -> Result<(), IpcError> + Send + 'static,
    {
        let policy = self.config.policy_snapshot();
        let settings = self.config.settings_snapshot();
        let available_tools = self
            .compute_available_tools(None, &policy, settings.terminal_shell)
            .await?;

        // 严格遵守状态锁序：`prompt_assets_write_lock` 必须先于 `settings_write_lock`。
        let _assets_guard = self.config.lock_prompt_assets_write().await;
        let settings_guard = if cleared_preset_id.is_some() {
            Some(self.config.lock_settings_write().await)
        } else {
            None
        };
        let config_dir = self.config.config_dir().to_path_buf();
        tokio::task::spawn_blocking(move || mutate(&config_dir))
            .await
            .map_err(|_| IpcError::internal_error("更新提示词资产后台任务异常终止"))??;

        if let (Some(guard), Some(preset_id)) =
            (settings_guard.as_ref(), cleared_preset_id.as_deref())
        {
            self.clear_dangling_default_preset_if_matches(guard, preset_id)
                .await?;
        }

        let config_dir = self.config.config_dir().to_path_buf();
        let settings_latest = self.config.settings_snapshot();
        tokio::task::spawn_blocking(move || {
            collect_prompt_assets_snapshot(
                &config_dir,
                None,
                false,
                &settings_latest,
                &available_tools,
            )
        })
        .await
        .map_err(|_| IpcError::internal_error("读取提示词资产快照后台任务异常终止"))
    }

    /// 2. 校验并原子保存用户全局提示词资产（`profile` / `preset` / `rule` / `template`），若禁用默认预设则同步清理配置引用，返回最新全局快照。
    pub async fn save_prompt_asset(
        &self,
        input: PromptAssetSaveInput,
    ) -> Result<PromptAssetsSnapshotDto, IpcError> {
        validate_save_input(&input)?;
        let disabled_preset_id = match &input {
            PromptAssetSaveInput::Preset {
                id, enabled: false, ..
            } => Some(id.clone()),
            _ => None,
        };
        self.run_asset_mutation_with_snapshot(disabled_preset_id, move |config_dir| {
            apply_save_to_disk(config_dir, input)
        })
        .await
    }

    /// 3. 校验并删除用户全局提示词资产（严禁删除内置 `code-assistant` 与空间/能力包只读项），若删除默认预设则同步清理配置引用，返回最新全局快照。
    pub async fn delete_prompt_asset(
        &self,
        input: PromptAssetDeleteInput,
    ) -> Result<PromptAssetsSnapshotDto, IpcError> {
        let deleted_preset_id = match &input {
            PromptAssetDeleteInput::Preset { id, .. } => Some(id.clone()),
            _ => None,
        };
        self.run_asset_mutation_with_snapshot(deleted_preset_id, move |config_dir| {
            apply_delete_to_disk(config_dir, input)
        })
        .await
    }

    /// 4. 校验源目录并安全导入至 `<app_config_dir>/skills/<id>/`（拒绝符号链接/重解析点、超限与未开启覆写冲突）。
    pub async fn import_skill_directory(
        &self,
        input: ImportSkillDirectoryInput,
    ) -> Result<ImportSkillDirectoryResultDto, IpcError> {
        let source_path = validate_raw_source_dir(&input.source_dir)?;
        let policy = self.config.policy_snapshot();
        let settings = self.config.settings_snapshot();
        let available_tools = self
            .compute_available_tools(None, &policy, settings.terminal_shell)
            .await?;

        let _assets_guard = self.config.lock_prompt_assets_write().await;
        let config_dir = self.config.config_dir().to_path_buf();
        let overwrite = input.overwrite;
        tokio::task::spawn_blocking(move || {
            let summary =
                import_skill_directory(&config_dir, &source_path, ImportSkillOptions { overwrite })
                    .map_err(map_prompt_asset_error)?;
            Ok(ImportSkillDirectoryResultDto {
                skill: skill_to_summary_dto(summary.skill, &available_tools),
                file_count: u32::try_from(summary.file_count).unwrap_or(u32::MAX),
                total_bytes: summary.total_bytes,
                replaced_existing: summary.replaced_existing,
            })
        })
        .await
        .map_err(|_| IpcError::internal_error("导入技能目录后台任务异常终止"))?
    }

    /// 5. 校验 `defaultPresetId`（允许 `None` 或已启用已知预设）、`externalInstructionsEnabled` 与 `extendedPromptCacheTtl` 并原子更新 `settings.json`。
    pub async fn update_prompt_settings(
        &self,
        input: UpdatePromptSettingsInput,
    ) -> Result<PromptSettingsDto, IpcError> {
        let normalized = normalize_optional_preset_id(input.default_preset_id.as_deref())?;
        let validated_preset_id = validate_default_preset_id(normalized.as_deref())?;

        let _assets_guard = self.config.lock_prompt_assets_write().await;
        let settings_guard = self.config.lock_settings_write().await;

        if let Some(ref target_id) = validated_preset_id {
            let config_dir = self.config.config_dir().to_path_buf();
            let report = tokio::task::spawn_blocking(move || discover_presets(Some(&config_dir)))
                .await
                .map_err(|_| IpcError::internal_error("校验预设引用后台任务异常终止"))?;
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

        let mut next_settings = self.config.settings_snapshot();
        next_settings.default_preset_id = validated_preset_id;
        next_settings.external_instructions_enabled = input.external_instructions_enabled;
        next_settings.extended_prompt_cache_ttl = input.extended_prompt_cache_ttl;
        let validated = validate_app_settings_config(&next_settings)?;
        self.config
            .persist_settings(&settings_guard, validated.clone())
            .await?;

        Ok(PromptSettingsDto {
            default_preset_id: validated.default_preset_id,
            external_instructions_enabled: validated.external_instructions_enabled,
            extended_prompt_cache_ttl: validated.extended_prompt_cache_ttl,
        })
    }

    /// 6. 按闭集枚举安全解析并确保 `<app_config_dir>` 下对应资产目录存在（防符号链接与目录联接）。
    pub async fn resolve_prompt_assets_dir(
        &self,
        kind: PromptAssetDirKind,
    ) -> Result<PathBuf, IpcError> {
        let _assets_guard = self.config.lock_prompt_assets_write().await;
        let config_dir = self.config.config_dir();
        let target = match kind {
            PromptAssetDirKind::Root => config_dir.to_path_buf(),
            PromptAssetDirKind::Presets => config_dir.join("presets"),
            PromptAssetDirKind::Rules => config_dir.join("rules"),
            PromptAssetDirKind::Skills => config_dir.join("skills"),
            PromptAssetDirKind::Templates => config_dir.join("templates"),
        };
        tokio::task::spawn_blocking(move || {
            ensure_safe_directory(&target).map_err(map_dir_ensure_error)
        })
        .await
        .map_err(|_| IpcError::internal_error("准备提示词资产目录后台任务异常终止"))?
    }
}
