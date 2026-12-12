//! 自动生成的内嵌模型元数据目录、四级字段合并解析与单步微美元计费原语（ADR-0027）。
//!
//! 约束：
//! - 静态快照由 `bun run catalog:sync` 从 `models.dev` 与 OpenRouter 自动生成至
//!   `crates/runtime-config/data/model-catalog.generated.json`，运行期零联网、零外部依赖；
//! - 四级优先级（字段级合并）：L1 用户 `modelOverrides` > L2 预设精确/同预设归一化目录
//!   > L3 跨厂商 `canonical` 归一化目录 / `agent-core` 老模型族表 > L4 保底 `32_768` 与无定价；
//! - 计费严格遵循 `agent-core::TokenUsage` 口径（`input_tokens` 含缓存读写，`output_tokens` 含推理），
//!   以整数微美元（`1 USD = 1_000_000`）结算避免浮点累加漂移。

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use agent_core::{
    DEFAULT_CONTEXT_WINDOW_TOKENS, ProtocolKind, TokenUsage, lookup_model_context_window,
    normalize_catalog_model_key,
};
use serde::{Deserialize, Serialize};

use crate::model_overrides::{MAX_MODEL_PRICE_PER_MILLION, ModelOverrideConfig};
use runtime_dto::{
    FlatModelPricingDto, MetadataSourceDto, ModelPricingDto, ProviderPresetIdDto,
    ResolvedModelMetaDto,
};

/// 由 `scripts/sync-model-catalog.ts` 自动生成的内嵌模型目录 JSON。
const EMBEDDED_CATALOG_JSON: &str = include_str!("../data/model-catalog.generated.json");

/// 目录单模型基础规格（反序列化自 `model-catalog.generated.json`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogModelSpec {
    pub display_name: String,
    pub context_window: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ModelPricingDto>,
}

/// 自动生成的顶层模型目录结构。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelCatalog {
    pub schema_version: u32,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub presets: BTreeMap<String, BTreeMap<String, CatalogModelSpec>>,
    #[serde(default)]
    pub canonical: BTreeMap<String, CatalogModelSpec>,
}

#[derive(Debug)]
struct PresetBucketIndex {
    exact: HashMap<String, CatalogModelSpec>,
    lowercase: HashMap<String, CatalogModelSpec>,
    normalized: HashMap<String, CatalogModelSpec>,
}

/// 预设桶内归一化键：保留带 `/` 模型 ID 的厂商命名空间，避免聚合预设（如 OpenRouter、DashScope）
/// 中不同厂商同名模型互相碰撞或把未知厂商前缀误标为 `Catalog`。
fn preset_scoped_normalized_key(model_id: &str) -> String {
    let trimmed = model_id.trim();
    if let Some((vendor, rest)) = trimmed.rsplit_once('/') {
        let norm_vendor = vendor.trim().to_ascii_lowercase();
        let norm_rest = normalize_catalog_model_key(rest);
        if norm_vendor.is_empty() || norm_rest.is_empty() {
            return String::new();
        }
        format!("{norm_vendor}/{norm_rest}")
    } else {
        normalize_catalog_model_key(trimmed)
    }
}

/// 运行期加速查询索引（只读，由 `OnceLock` 惰性初始化一次）。
#[derive(Debug)]
pub struct CatalogIndex {
    raw: ModelCatalog,
    presets: HashMap<String, PresetBucketIndex>,
    canonical_lower: HashMap<String, CatalogModelSpec>,
    canonical_normalized: HashMap<String, CatalogModelSpec>,
}

impl CatalogIndex {
    /// 从原始 [`ModelCatalog`] 构建查询索引（便于单测构造隔离目录）。
    #[must_use]
    pub fn from_catalog(raw: ModelCatalog) -> Self {
        let mut presets = HashMap::with_capacity(raw.presets.len());
        for (preset_key, models) in &raw.presets {
            let mut exact = HashMap::with_capacity(models.len());
            let mut lowercase = HashMap::with_capacity(models.len());
            let mut normalized = HashMap::with_capacity(models.len());
            for (model_id, spec) in models {
                exact.insert(model_id.clone(), spec.clone());
                lowercase
                    .entry(model_id.to_ascii_lowercase())
                    .or_insert_with(|| spec.clone());
                let norm = preset_scoped_normalized_key(model_id);
                if !norm.is_empty() {
                    normalized.entry(norm).or_insert_with(|| spec.clone());
                }
            }
            presets.insert(
                preset_key.clone(),
                PresetBucketIndex {
                    exact,
                    lowercase,
                    normalized,
                },
            );
        }

        let mut canonical_lower = HashMap::with_capacity(raw.canonical.len());
        let mut canonical_normalized = HashMap::with_capacity(raw.canonical.len());
        for (model_id, spec) in &raw.canonical {
            canonical_lower
                .entry(model_id.to_ascii_lowercase())
                .or_insert_with(|| spec.clone());
            let norm = normalize_catalog_model_key(model_id);
            if !norm.is_empty() {
                canonical_normalized
                    .entry(norm)
                    .or_insert_with(|| spec.clone());
            }
        }

        Self {
            raw,
            presets,
            canonical_lower,
            canonical_normalized,
        }
    }

    /// 返回底层原始 [`ModelCatalog`] 引用（供校验与统计使用）。
    #[must_use]
    pub fn catalog(&self) -> &ModelCatalog {
        &self.raw
    }

    fn lookup_preset_spec(&self, preset_key: &str, model_id: &str) -> Option<&CatalogModelSpec> {
        let bucket = self.presets.get(preset_key)?;
        if let Some(spec) = bucket.exact.get(model_id) {
            return Some(spec);
        }
        let lower = model_id.to_ascii_lowercase();
        if let Some(spec) = bucket.lowercase.get(&lower) {
            return Some(spec);
        }
        let norm = preset_scoped_normalized_key(model_id);
        if norm.is_empty() {
            return None;
        }
        bucket.normalized.get(&norm)
    }

    fn lookup_canonical_spec(&self, model_id: &str) -> Option<&CatalogModelSpec> {
        let lower = model_id.to_ascii_lowercase();
        if let Some(spec) = self.canonical_lower.get(&lower) {
            return Some(spec);
        }
        let norm = normalize_catalog_model_key(model_id);
        if norm.is_empty() {
            return None;
        }
        self.canonical_normalized.get(&norm)
    }

    /// 按四级字段级合并规则解析单模型元数据。
    #[must_use]
    pub fn resolve_model_meta(
        &self,
        preset: ProviderPresetIdDto,
        protocol: ProtocolKind,
        model_id: &str,
        override_cfg: Option<&ModelOverrideConfig>,
    ) -> ResolvedModelMetaDto {
        let trimmed = model_id.trim();
        let (catalog_spec, catalog_source) = match preset_catalog_key(preset)
            .and_then(|key| self.lookup_preset_spec(key, trimmed))
        {
            Some(spec) => (Some(spec), MetadataSourceDto::Catalog),
            None => match self.lookup_canonical_spec(trimmed) {
                Some(spec) => (Some(spec), MetadataSourceDto::CatalogInferred),
                None => (None, MetadataSourceDto::Default),
            },
        };

        let display_name = override_cfg
            .and_then(|ov| ov.display_name.clone())
            .or_else(|| catalog_spec.map(|spec| spec.display_name.clone()));

        let (context_window, context_window_source) =
            if let Some(window) = override_cfg.and_then(|ov| ov.context_window) {
                (window, MetadataSourceDto::Override)
            } else if let Some(spec) = catalog_spec {
                (spec.context_window, catalog_source)
            } else if let Some(family_window) = lookup_model_context_window(protocol, trimmed) {
                (family_window, MetadataSourceDto::CatalogInferred)
            } else {
                (DEFAULT_CONTEXT_WINDOW_TOKENS, MetadataSourceDto::Default)
            };

        let max_output_tokens = override_cfg
            .and_then(|ov| ov.max_output_tokens)
            .or_else(|| catalog_spec.and_then(|spec| spec.max_output_tokens));

        let (pricing, pricing_source) = if let Some(flat) = override_cfg.and_then(|ov| ov.pricing) {
            (
                Some(ModelPricingDto::from(FlatModelPricingDto::from(&flat))),
                Some(MetadataSourceDto::Override),
            )
        } else if let Some(spec_pricing) = catalog_spec.and_then(|spec| spec.pricing.clone()) {
            (Some(spec_pricing), Some(catalog_source))
        } else {
            (None, None)
        };

        ResolvedModelMetaDto {
            display_name,
            context_window,
            context_window_source,
            max_output_tokens,
            pricing,
            pricing_source,
        }
    }
}

/// 返回编译期解析并缓存的全局内嵌目录索引。
#[must_use]
pub fn embedded_catalog() -> &'static CatalogIndex {
    static INDEX: OnceLock<CatalogIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let parsed = serde_json::from_str::<ModelCatalog>(EMBEDDED_CATALOG_JSON)
            .expect("内嵌模型目录 JSON 解析失败");
        CatalogIndex::from_catalog(parsed)
    })
}

/// 解析内嵌原始 JSON 字符串（供测试强断言内嵌快照格式合法）。
pub fn parse_embedded_catalog_strict() -> Result<ModelCatalog, serde_json::Error> {
    serde_json::from_str(EMBEDDED_CATALOG_JSON)
}

/// 将内置预设枚举映射为目录 `presets` 键名；`Custom` 返回 `None`。
#[must_use]
pub const fn preset_catalog_key(preset: ProviderPresetIdDto) -> Option<&'static str> {
    match preset {
        ProviderPresetIdDto::Anthropic => Some("anthropic"),
        ProviderPresetIdDto::Openai => Some("openai"),
        ProviderPresetIdDto::Deepseek => Some("deepseek"),
        ProviderPresetIdDto::Openrouter => Some("openrouter"),
        ProviderPresetIdDto::Moonshot => Some("moonshot"),
        ProviderPresetIdDto::Zhipu => Some("zhipu"),
        ProviderPresetIdDto::Dashscope => Some("dashscope"),
        ProviderPresetIdDto::Custom => None,
    }
}

/// 使用全局内嵌目录解析单个模型的生效元数据。
#[must_use]
pub fn resolve_model_meta(
    preset: ProviderPresetIdDto,
    protocol: ProtocolKind,
    model_id: &str,
    override_cfg: Option<&ModelOverrideConfig>,
) -> ResolvedModelMetaDto {
    embedded_catalog().resolve_model_meta(preset, protocol, model_id, override_cfg)
}

/// 批量解析指定连接配置下多个模型的生效元数据，返回按模型 ID 排序的映射。
#[must_use]
pub fn resolve_models_for_preset<'a>(
    preset: ProviderPresetIdDto,
    protocol: ProtocolKind,
    models: impl IntoIterator<Item = &'a str>,
    overrides: &BTreeMap<String, ModelOverrideConfig>,
) -> BTreeMap<String, ResolvedModelMetaDto> {
    let catalog = embedded_catalog();
    let mut resolved = BTreeMap::new();
    for model_id in models {
        if resolved.contains_key(model_id) {
            continue;
        }
        let meta = catalog.resolve_model_meta(preset, protocol, model_id, overrides.get(model_id));
        resolved.insert(model_id.to_owned(), meta);
    }
    resolved
}

fn rate_to_pico_usd_per_token(rate_usd_per_million: f64) -> Option<u128> {
    if !rate_usd_per_million.is_finite()
        || !(0.0..=MAX_MODEL_PRICE_PER_MILLION).contains(&rate_usd_per_million)
    {
        return None;
    }
    // 1 USD / 1M tokens == 1_000_000 pico-USD / token（精确覆盖小数点后 6 位单价）。
    let scaled = (rate_usd_per_million * 1_000_000.0).round();
    if !scaled.is_finite() || scaled < 0.0 {
        return None;
    }
    Some(scaled as u128)
}

/// 根据单步归一化 `TokenUsage` 与模型定价计算单步费用（整数微美元，`1 USD = 1_000_000`）。
///
/// 口径：
/// - `usage.input_tokens` 已包含 `cache_read_tokens` 与 `cache_creation_tokens`，计算未命中缓存的
///   基础输入时以 `saturating_sub` 扣减，避免重复计费；
/// - `usage.output_tokens` 已包含推理 Token，按输出单价计费；
/// - 存在 `context_tiers` 时，按单次总输入 `usage.input_tokens` 命中满足 `>` 门槛的最高档位；
/// - 任一所需单价非法（NaN / 负数 / 越界）时返回 `None`。
#[must_use]
pub fn calculate_step_cost_micro_usd(pricing: &ModelPricingDto, usage: &TokenUsage) -> Option<u64> {
    let active_tier = pricing
        .context_tiers
        .iter()
        .filter(|tier| usage.input_tokens > tier.above_input_tokens)
        .max_by_key(|tier| tier.above_input_tokens);

    let (raw_in, raw_out, raw_cr, raw_cw) = match active_tier {
        Some(tier) => (
            tier.input_per_million,
            tier.output_per_million,
            tier.cache_read_per_million
                .or(pricing.cache_read_per_million),
            tier.cache_write_per_million
                .or(pricing.cache_write_per_million),
        ),
        None => (
            pricing.input_per_million,
            pricing.output_per_million,
            pricing.cache_read_per_million,
            pricing.cache_write_per_million,
        ),
    };

    let p_in = rate_to_pico_usd_per_token(raw_in)?;
    let p_out = rate_to_pico_usd_per_token(raw_out)?;
    let p_cr = match raw_cr {
        Some(v) => rate_to_pico_usd_per_token(v)?,
        None => p_in,
    };
    let p_cw = match raw_cw {
        Some(v) => rate_to_pico_usd_per_token(v)?,
        None => p_in,
    };

    let cache_read = usage.cache_read_tokens.unwrap_or(0);
    let cache_write = usage.cache_creation_tokens.unwrap_or(0);
    let uncached_input = usage
        .input_tokens
        .saturating_sub(cache_read.saturating_add(cache_write));

    let total_pico = u128::from(uncached_input)
        .saturating_mul(p_in)
        .saturating_add(u128::from(cache_read).saturating_mul(p_cr))
        .saturating_add(u128::from(cache_write).saturating_mul(p_cw))
        .saturating_add(u128::from(usage.output_tokens).saturating_mul(p_out));

    // 四舍五入换算为微美元（1 micro-USD = 1_000_000 pico-USD）。
    let rounded_micro = total_pico.saturating_add(500_000) / 1_000_000;
    u64::try_from(rounded_micro).ok()
}

#[cfg(test)]
#[path = "tests/model_catalog.rs"]
mod tests;
