//! 自动生成的内嵌模型元数据目录、服务商无关精确匹配解析与单步微美元计费原语（ADR-0027）。
//!
//! 约束：
//! - 静态快照由 `bun run catalog:sync` 从 `models.dev` 与 OpenRouter 自动生成至
//!   `crates/runtime-config/data/model-catalog.generated.json`，运行期零联网、零外部依赖；
//! - 解析完全忽略服务商预设与协议，按字段级优先级合并：
//!   L1 用户 `modelOverrides` > L2 模型名精确匹配（大小写不敏感，带 `厂商/` 前缀时兼容取斜杠后模型名精确匹配；
//!   无日期剥离、无老模型族前缀猜测）> L3 默认窗口 `200_000` 与无定价；
//! - 计费严格遵循 `agent-core::TokenUsage` 口径（`input_tokens` 含缓存读写，`output_tokens` 含推理），
//!   以整数微美元（`1 USD = 1_000_000`）结算避免浮点累加漂移。

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use agent_core::{DEFAULT_CONTEXT_WINDOW_TOKENS, TokenUsage};
use serde::{Deserialize, Serialize};

use crate::model_overrides::{MAX_MODEL_PRICE_PER_MILLION, ModelOverrideConfig};
use runtime_dto::{FlatModelPricingDto, ModelPricingDto, ResolvedModelMetaDto};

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_vision: Option<bool>,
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

/// 取小写去空白后的裸模型名：若含 `厂商/` 前缀（如 `anthropic/claude-fable-5`），返回最后一个 `/` 后的非空段。
fn bare_model_name(lower: &str) -> &str {
    lower
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(lower)
}

/// 返回预设桶合并优先级：原生预设（字典序）优先于聚合转售桶（`openrouter` 优先于 `dashscope`）。
fn preset_bucket_priority(preset_key: &str) -> (u8, &str) {
    match preset_key {
        "openrouter" => (1, preset_key),
        "dashscope" => (2, preset_key),
        _ => (0, preset_key),
    }
}

/// 运行期服务商无关的精确查询索引（只读，由 `OnceLock` 惰性初始化一次）。
#[derive(Debug)]
pub struct CatalogIndex {
    raw: ModelCatalog,
    canonical_lower: HashMap<String, CatalogModelSpec>,
    preset_exact_lower: HashMap<String, CatalogModelSpec>,
    preset_bare_lower: HashMap<String, CatalogModelSpec>,
}

impl CatalogIndex {
    /// 从原始 [`ModelCatalog`] 构建服务商无关的精确查询索引（便于单测构造隔离目录）。
    #[must_use]
    pub fn from_catalog(raw: ModelCatalog) -> Self {
        let mut canonical_lower = HashMap::with_capacity(raw.canonical.len());
        for (model_id, spec) in &raw.canonical {
            let lower = model_id.trim().to_ascii_lowercase();
            if !lower.is_empty() {
                canonical_lower.entry(lower).or_insert_with(|| spec.clone());
            }
        }

        let mut ordered_presets: Vec<(&String, &BTreeMap<String, CatalogModelSpec>)> =
            raw.presets.iter().collect();
        ordered_presets.sort_by_key(|(key, _)| preset_bucket_priority(key.as_str()));

        let mut preset_exact_lower = HashMap::new();
        let mut preset_bare_lower = HashMap::new();
        for (_, models) in ordered_presets {
            for (model_id, spec) in models {
                let lower = model_id.trim().to_ascii_lowercase();
                if lower.is_empty() {
                    continue;
                }
                preset_exact_lower
                    .entry(lower.clone())
                    .or_insert_with(|| spec.clone());
                let bare = bare_model_name(&lower);
                if !bare.is_empty() && !canonical_lower.contains_key(bare) {
                    preset_bare_lower
                        .entry(bare.to_owned())
                        .or_insert_with(|| spec.clone());
                }
            }
        }

        Self {
            raw,
            canonical_lower,
            preset_exact_lower,
            preset_bare_lower,
        }
    }

    /// 返回底层原始 [`ModelCatalog`] 引用（供校验与统计使用）。
    #[must_use]
    pub fn catalog(&self) -> &ModelCatalog {
        &self.raw
    }

    /// 按模型本身名字做服务商无关精确匹配（大小写不敏感；含 `厂商/` 前缀时兼容取斜杠后模型名精确匹配）。
    ///
    /// 优先级：原生 `canonical` 精确/裸名 > 合并预设完整键 > 合并预设剥离 `厂商/` 后的精确裸名。
    #[must_use]
    pub fn lookup_exact_spec(&self, model_id: &str) -> Option<&CatalogModelSpec> {
        let lower = model_id.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        let bare = bare_model_name(&lower);
        self.canonical_lower
            .get(&lower)
            .or_else(|| self.canonical_lower.get(bare))
            .or_else(|| self.preset_exact_lower.get(&lower))
            .or_else(|| self.preset_bare_lower.get(bare))
    }

    /// 判断指定模型（结合用户覆写）是否具备明确对齐的上下文窗口上限（非 200k 兜底默认值）。
    #[must_use]
    pub fn has_known_context_window(
        &self,
        model_id: &str,
        override_cfg: Option<&ModelOverrideConfig>,
    ) -> bool {
        override_cfg.and_then(|ov| ov.context_window).is_some()
            || self.lookup_exact_spec(model_id).is_some()
    }

    /// 按“用户覆写 > 精确模型名目录 > 默认 200k”字段级合并解析单模型元数据。
    #[must_use]
    pub fn resolve_model_meta(
        &self,
        model_id: &str,
        override_cfg: Option<&ModelOverrideConfig>,
    ) -> ResolvedModelMetaDto {
        let catalog_spec = self.lookup_exact_spec(model_id);

        let display_name = override_cfg
            .and_then(|ov| ov.display_name.clone())
            .or_else(|| catalog_spec.map(|spec| spec.display_name.clone()));

        let context_window = override_cfg
            .and_then(|ov| ov.context_window)
            .or_else(|| catalog_spec.map(|spec| spec.context_window))
            .unwrap_or(DEFAULT_CONTEXT_WINDOW_TOKENS);

        let max_output_tokens = override_cfg
            .and_then(|ov| ov.max_output_tokens)
            .or_else(|| catalog_spec.and_then(|spec| spec.max_output_tokens));

        let pricing = override_cfg
            .and_then(|ov| ov.pricing)
            .map(|flat| ModelPricingDto::from(FlatModelPricingDto::from(&flat)))
            .or_else(|| catalog_spec.and_then(|spec| spec.pricing.clone()));

        let supports_vision = override_cfg
            .and_then(|ov| ov.supports_vision)
            .or_else(|| catalog_spec.and_then(|spec| spec.supports_vision));

        ResolvedModelMetaDto {
            display_name,
            context_window,
            max_output_tokens,
            pricing,
            supports_vision,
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

/// 使用全局内嵌目录按模型名精确解析单个模型的生效元数据。
#[must_use]
pub fn resolve_model_meta(
    model_id: &str,
    override_cfg: Option<&ModelOverrideConfig>,
) -> ResolvedModelMetaDto {
    embedded_catalog().resolve_model_meta(model_id, override_cfg)
}

/// 判断指定模型（结合用户覆写）在全局内嵌目录中是否具备明确对齐的上下文窗口上限。
#[must_use]
pub fn has_known_context_window(
    model_id: &str,
    override_cfg: Option<&ModelOverrideConfig>,
) -> bool {
    embedded_catalog().has_known_context_window(model_id, override_cfg)
}

/// 批量按模型名精确解析多个模型的生效元数据，返回按模型 ID 排序的映射。
#[must_use]
pub fn resolve_models<'a>(
    models: impl IntoIterator<Item = &'a str>,
    overrides: &BTreeMap<String, ModelOverrideConfig>,
) -> BTreeMap<String, ResolvedModelMetaDto> {
    let catalog = embedded_catalog();
    let mut resolved = BTreeMap::new();
    for model_id in models {
        if resolved.contains_key(model_id) {
            continue;
        }
        let meta = catalog.resolve_model_meta(model_id, overrides.get(model_id));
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
