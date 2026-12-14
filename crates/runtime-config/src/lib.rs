#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `runtime-config`：静态 JSON 配置原子持久化、服务商预设注册表、内嵌模型元数据目录与单步计费（见 ADR-0021、ADR-0027、ADR-0028、ADR-0029 第 1 节）。
//!
//! 严格纯同步、零网络、零异步运行时、零协议适配器、零终端/审批引擎/工具/存储/桌面壳依赖。

pub mod config_store;
pub mod default_model;
pub mod model_catalog;
pub mod model_overrides;
pub mod model_refs;
pub mod policy_config;
pub mod provider_config;
pub mod provider_presets;
pub mod settings_config;

pub use config_store::{
    ConfigPaths, POLICY_CONFIG_FILENAME, PROVIDERS_CONFIG_FILENAME, SETTINGS_CONFIG_FILENAME,
};
pub use default_model::{
    apply_default_model_to_store, reconcile_store_after_profiles_change, resolve_default_model,
    validate_default_model_in_store,
};
pub use model_catalog::{
    CatalogIndex, CatalogModelSpec, ModelCatalog, calculate_step_cost_micro_usd, embedded_catalog,
    has_known_context_window, parse_embedded_catalog_strict, resolve_model_meta, resolve_models,
};
pub use model_overrides::{
    FlatModelPricingConfig, MAX_MODEL_MAX_OUTPUT_TOKENS, MAX_MODEL_PRICE_PER_MILLION,
    MIN_MODEL_MAX_OUTPUT_TOKENS, ModelOverrideConfig, validate_model_override_dtos,
    validate_model_overrides, validate_single_model_override,
};
pub use model_refs::{MAX_RECENT_MODELS, ModelRefConfig, converge_model_refs, record_recent_model};
pub use policy_config::{
    DEFAULT_PROTECTED_PATHS, PersistentPolicyConfig, WorkspaceTrustDelta,
    load_policy_config_or_default, normalize_trust_path_key, save_policy_config_atomic,
    trust_paths_equivalent, validate_persistent_policy_config, validate_protected_paths,
};
pub use provider_config::{
    CustomConnectionConfig, MAX_MAX_OUTPUT_TOKENS, MAX_MODEL_CONTEXT_WINDOW, MAX_MODEL_ID_CHARS,
    MIN_MAX_OUTPUT_TOKENS, MIN_MODEL_CONTEXT_WINDOW, NormalizedOrigin, ProviderProfileConfig,
    ProviderStoreConfig, extract_normalized_origin, infer_openai_chat_system_role,
    load_provider_store_or_default, profile_credential_key, save_provider_store_atomic,
    validate_base_url, validate_custom_connection, validate_max_output_tokens,
    validate_max_output_tokens_for_protocol, validate_model, validate_model_list,
    validate_profile_id, validate_profile_name, validate_provider_profile,
    validate_provider_store_config,
};
pub use provider_presets::{
    OpenAiChatSystemRole, PROVIDER_PRESETS, ProviderPresetSpec, ResolvedConnection,
    find_provider_preset, list_provider_preset_dtos, resolve_connection_spec,
};
pub use settings_config::{
    AppSettingsConfig, DEFAULT_REASONING_EFFORT, MAX_MAX_STEPS, MAX_PRESET_SLUG_BYTES,
    MIN_MAX_STEPS, is_valid_preset_slug, load_settings_config_or_default,
    save_settings_config_atomic, validate_app_settings_config,
    validate_auto_compact_threshold_percent, validate_default_preset_id, validate_max_steps,
    validate_universal_reasoning_effort,
};
