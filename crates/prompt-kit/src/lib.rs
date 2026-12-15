#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `prompt-kit`：纯 Rust 提示词与技能资产底座（ADR-0032）。
//!
//! 职责边界：
//! - L0 极简通用平台内核与唯一内置只读预设 `code-assistant`；
//! - `<app_config_dir>` 与已信任工作区的资产安全发现（软链逃逸拦截与 256 KiB 有界读取）；
//! - 逐层 UTF-8 安全字节预算裁决与结构化 `PromptDiagnostic`；
//! - 三段式确定性 `PromptCompiler` 与 `PromptCacheKey`。
//!
//! 零异步运行时、零网络/HTTP、零数据库、零桌面壳依赖。

pub mod asset_store;
pub mod budget;
pub mod builtin;
pub mod cache_key;
pub mod compiler;
pub mod diagnostics;
pub mod discovery;
pub mod frontmatter;
pub mod fs_guard;
pub mod presets;
pub mod skill_hook;
pub mod skill_import;
mod skill_manifest;
pub mod skill_tools;
pub mod skills;
pub mod templates;
pub mod turn_context;
pub mod types;

pub use asset_store::{
    SavePresetInput, SaveProfileInput, SaveRuleInput, SaveTemplateInput, clear_profile,
    delete_preset, delete_rule, delete_skill, delete_template, read_profile, save_preset,
    save_profile, save_rule, save_template, set_rule_enabled, validate_asset_slug,
    validate_preset_writable_id, validate_template_slug,
};
pub use budget::{
    BudgetedRule, apply_profile_budget, apply_rule_layer_budget, truncate_utf8_to_bytes,
};
pub use builtin::{BUILTIN_CORE_KERNEL, builtin_code_assistant_preset, builtin_presets};
pub use cache_key::build_prompt_cache_key;
pub use compiler::{CompilePromptInput, PromptCompiler};
pub use diagnostics::{DiagnosticSeverity, PromptDiagnostic, PromptDiagnosticKind};
pub use discovery::{
    PresetDiscoveryReport, ProfileDiscoveryReport, RuleDiscoveryReport, discover_global_rules,
    discover_presets, discover_profile, discover_workspace_rules,
};
pub use frontmatter::{
    AssetFrontmatter, ParsedMarkdown, clean_optional_string_list, clean_optional_text,
    parse_markdown_frontmatter, parse_yaml_with_budget, serialize_yaml_string, split_frontmatter,
};
pub use fs_guard::read_bounded_utf8;
pub use skill_hook::{SkillRuntimeBundle, SkillToolRestrictionHook};
pub use skill_import::{
    ImportSkillOptions, ImportedSkillSummary, MAX_SKILL_IMPORT_FILES, MAX_SKILL_IMPORT_TOTAL_BYTES,
    import_skill_directory,
};
pub use skill_tools::{
    ActiveSkillsTracker, LoadSkillTool, ReadSkillResourceTool, TOOL_LOAD_SKILL,
    TOOL_READ_SKILL_RESOURCE,
};
pub use skills::{
    discover_global_skills, discover_skills, discover_workspace_skills, filter_authorized_skills,
    format_skill_index_block, is_windows_reserved_name, read_skill_instructions, validate_skill_id,
};
pub use templates::{
    ExpandTemplateInput, PromptTemplate, RESERVED_TEMPLATE_SLUGS, TemplateArgSpec,
    TemplateDiscoveryReport, discover_global_templates, discover_templates,
    discover_workspace_templates, expand_template, expand_template_body, is_reserved_template_slug,
};
pub use turn_context::{
    extract_explicit_skills_from_user_message, render_turn_runtime_context_delta,
    render_turn_runtime_context_full,
};
pub use types::{
    AssetSource, BUILTIN_CODE_ASSISTANT_ID, CompiledPrompt, EffectivePromptBreakdown,
    FilteredSkills, GLOBAL_RULES_BUDGET_BYTES, LoadedPromptSource, MAX_ASSET_FILE_READ_BYTES,
    PROFILE_FILENAME, PresetSpec, PromptAssetError, PromptCacheKey, PromptLayer, RuleDocument,
    SINGLE_RULE_BUDGET_BYTES, SkillCompileOptions, SkillContextMode, SkillDiscoveryReport,
    SkillInvocationMode, SkillMissingToolsInfo, SkillSpec, TurnRuntimeContext,
    WORKSPACE_RULES_BUDGET_BYTES,
};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
