//! `providers.json` 单模型稀疏覆写配置模型与边界校验（ADR-0027）。
//!
//! 取代原 `modelContextWindows: BTreeMap<String, u64>`，统一承接按模型的展示名、
//! 上下文窗口、最大输出 Token 与平面单价覆写；全部字段缺省时自动省略不落盘。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::provider_config::{MAX_MODEL_CONTEXT_WINDOW, MIN_MODEL_CONTEXT_WINDOW, validate_model};
use runtime_dto::{FlatModelPricingDto, IpcError, ModelOverrideDto};

/// 单模型展示名最大字符数。
pub const MAX_MODEL_DISPLAY_NAME_CHARS: usize = 160;
/// 单模型自定义最大输出 Token 允许最小值。
pub const MIN_MODEL_MAX_OUTPUT_TOKENS: u64 = 1;
/// 单模型自定义最大输出 Token 允许最大值。
pub const MAX_MODEL_MAX_OUTPUT_TOKENS: u64 = 2_000_000;
/// 单模型自定义每百万 Token 单价允许最大值（USD / 1M tokens）。
pub const MAX_MODEL_PRICE_PER_MILLION: f64 = 100_000.0;

/// 落盘至 `providers.json` 的单模型平面单价配置（USD / 1M tokens）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlatModelPricingConfig {
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_per_million: Option<f64>,
}

impl From<FlatModelPricingDto> for FlatModelPricingConfig {
    fn from(value: FlatModelPricingDto) -> Self {
        Self {
            input_per_million: value.input_per_million,
            output_per_million: value.output_per_million,
            cache_read_per_million: value.cache_read_per_million,
            cache_write_per_million: value.cache_write_per_million,
        }
    }
}

impl From<&FlatModelPricingConfig> for FlatModelPricingDto {
    fn from(value: &FlatModelPricingConfig) -> Self {
        Self {
            input_per_million: value.input_per_million,
            output_per_million: value.output_per_million,
            cache_read_per_million: value.cache_read_per_million,
            cache_write_per_million: value.cache_write_per_million,
        }
    }
}

/// 落盘至 `providers.json` 的单模型稀疏覆写条目。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelOverrideConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<FlatModelPricingConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_vision: Option<bool>,
}

impl ModelOverrideConfig {
    /// 判断是否无任何有效覆写字段。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.display_name.is_none()
            && self.context_window.is_none()
            && self.max_output_tokens.is_none()
            && self.pricing.is_none()
            && self.supports_vision.is_none()
    }
}

impl From<ModelOverrideDto> for ModelOverrideConfig {
    fn from(value: ModelOverrideDto) -> Self {
        Self {
            display_name: value.display_name,
            context_window: value.context_window,
            max_output_tokens: value.max_output_tokens,
            pricing: value.pricing.map(FlatModelPricingConfig::from),
            supports_vision: value.supports_vision,
        }
    }
}

impl From<&ModelOverrideDto> for ModelOverrideConfig {
    fn from(value: &ModelOverrideDto) -> Self {
        Self {
            display_name: value.display_name.clone(),
            context_window: value.context_window,
            max_output_tokens: value.max_output_tokens,
            pricing: value.pricing.map(FlatModelPricingConfig::from),
            supports_vision: value.supports_vision,
        }
    }
}

impl From<&ModelOverrideConfig> for ModelOverrideDto {
    fn from(value: &ModelOverrideConfig) -> Self {
        Self {
            display_name: value.display_name.clone(),
            context_window: value.context_window,
            max_output_tokens: value.max_output_tokens,
            pricing: value.pricing.as_ref().map(FlatModelPricingDto::from),
            supports_vision: value.supports_vision,
        }
    }
}

fn validate_price_value(model: &str, field: &str, value: f64) -> Result<f64, IpcError> {
    if !value.is_finite() || !(0.0..=MAX_MODEL_PRICE_PER_MILLION).contains(&value) {
        return Err(IpcError::invalid_input(format!(
            "模型 `{model}` 的 {field} 单价须在 0 到 {MAX_MODEL_PRICE_PER_MILLION} 之间，当前为 {value}"
        )));
    }
    // 归一化 -0.0 为 0.0，保持序列化与比较稳定。
    Ok(if value == 0.0 { 0.0 } else { value })
}

fn validate_flat_pricing(
    model: &str,
    raw: &FlatModelPricingConfig,
) -> Result<FlatModelPricingConfig, IpcError> {
    let input_per_million = validate_price_value(model, "inputPerMillion", raw.input_per_million)?;
    let output_per_million =
        validate_price_value(model, "outputPerMillion", raw.output_per_million)?;
    let cache_read_per_million = raw
        .cache_read_per_million
        .map(|v| validate_price_value(model, "cacheReadPerMillion", v))
        .transpose()?;
    let cache_write_per_million = raw
        .cache_write_per_million
        .map(|v| validate_price_value(model, "cacheWritePerMillion", v))
        .transpose()?;
    Ok(FlatModelPricingConfig {
        input_per_million,
        output_per_million,
        cache_read_per_million,
        cache_write_per_million,
    })
}

fn validate_display_name(model: &str, raw: &str) -> Result<String, IpcError> {
    if raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input(format!(
            "模型 `{model}` 的展示名称不能包含控制字符"
        )));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input(format!(
            "模型 `{model}` 的展示名称不能为空白"
        )));
    }
    if trimmed.chars().count() > MAX_MODEL_DISPLAY_NAME_CHARS {
        return Err(IpcError::invalid_input(format!(
            "模型 `{model}` 的展示名称不能超过 {MAX_MODEL_DISPLAY_NAME_CHARS} 个字符"
        )));
    }
    Ok(trimmed.to_owned())
}

/// 校验并归一化单条 [`ModelOverrideConfig`]。
pub fn validate_single_model_override(
    model: &str,
    raw: &ModelOverrideConfig,
) -> Result<ModelOverrideConfig, IpcError> {
    let display_name = raw
        .display_name
        .as_deref()
        .map(|name| validate_display_name(model, name))
        .transpose()?;
    let context_window = match raw.context_window {
        None => None,
        Some(window) if (MIN_MODEL_CONTEXT_WINDOW..=MAX_MODEL_CONTEXT_WINDOW).contains(&window) => {
            Some(window)
        }
        Some(window) => {
            return Err(IpcError::invalid_input(format!(
                "模型 `{model}` 的上下文窗口须在 {MIN_MODEL_CONTEXT_WINDOW} 到 {MAX_MODEL_CONTEXT_WINDOW} 之间，当前为 {window}"
            )));
        }
    };
    let max_output_tokens = match raw.max_output_tokens {
        None => None,
        Some(limit)
            if (MIN_MODEL_MAX_OUTPUT_TOKENS..=MAX_MODEL_MAX_OUTPUT_TOKENS).contains(&limit) =>
        {
            Some(limit)
        }
        Some(limit) => {
            return Err(IpcError::invalid_input(format!(
                "模型 `{model}` 的最大输出 Token 须在 {MIN_MODEL_MAX_OUTPUT_TOKENS} 到 {MAX_MODEL_MAX_OUTPUT_TOKENS} 之间，当前为 {limit}"
            )));
        }
    };
    let pricing = raw
        .pricing
        .as_ref()
        .map(|p| validate_flat_pricing(model, p))
        .transpose()?;
    Ok(ModelOverrideConfig {
        display_name,
        context_window,
        max_output_tokens,
        pricing,
        supports_vision: raw.supports_vision,
    })
}

/// 校验并归一化按模型稀疏覆写表：键经 [`validate_model`] 校验且归一化后不得重复，
/// 全部字段为空的覆写条目在归一化后自动剔除不落盘。
pub fn validate_model_overrides(
    raw: &BTreeMap<String, ModelOverrideConfig>,
) -> Result<BTreeMap<String, ModelOverrideConfig>, IpcError> {
    let mut out = BTreeMap::new();
    let mut seen_keys = std::collections::HashSet::with_capacity(raw.len());
    for (raw_model, entry) in raw {
        let model = validate_model(raw_model)?;
        if !seen_keys.insert(model.clone()) {
            return Err(IpcError::invalid_input(format!(
                "模型 `{model}` 的覆写配置存在重复键"
            )));
        }
        let normalized = validate_single_model_override(&model, entry)?;
        if !normalized.is_empty() {
            out.insert(model, normalized);
        }
    }
    Ok(out)
}

/// 校验并归一化来自 IPC 的 `BTreeMap<String, ModelOverrideDto>`。
pub fn validate_model_override_dtos(
    raw: &BTreeMap<String, ModelOverrideDto>,
) -> Result<BTreeMap<String, ModelOverrideConfig>, IpcError> {
    let mut converted = BTreeMap::new();
    let mut seen_keys = std::collections::HashSet::with_capacity(raw.len());
    for (raw_model, entry) in raw {
        let model = validate_model(raw_model)?;
        if !seen_keys.insert(model.clone()) {
            return Err(IpcError::invalid_input(format!(
                "模型 `{model}` 的覆写配置存在重复键"
            )));
        }
        let normalized = validate_single_model_override(&model, &ModelOverrideConfig::from(entry))?;
        if !normalized.is_empty() {
            converted.insert(model, normalized);
        }
    }
    Ok(converted)
}
