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

pub mod budget;
pub mod builtin;
pub mod cache_key;
pub mod compiler;
pub mod diagnostics;
pub mod discovery;
pub mod frontmatter;
pub mod fs_guard;
pub mod presets;
pub mod types;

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
pub use types::{
    AssetSource, BUILTIN_CODE_ASSISTANT_ID, CompiledPrompt, EffectivePromptBreakdown,
    GLOBAL_RULES_BUDGET_BYTES, LoadedPromptSource, MAX_ASSET_FILE_READ_BYTES, PresetSpec,
    PromptCacheKey, PromptLayer, RuleDocument, SINGLE_RULE_BUDGET_BYTES,
    WORKSPACE_RULES_BUDGET_BYTES,
};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
