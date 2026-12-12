use std::collections::BTreeMap;

use agent_core::{DEFAULT_CONTEXT_WINDOW_TOKENS, ProtocolKind, TokenUsage};

use crate::model_catalog::{
    CatalogIndex, CatalogModelSpec, ModelCatalog, calculate_step_cost_micro_usd, embedded_catalog,
    parse_embedded_catalog_strict, preset_catalog_key, resolve_model_meta,
};
use crate::model_overrides::{FlatModelPricingConfig, ModelOverrideConfig};
use crate::provider_presets::PROVIDER_PRESETS;
use runtime_dto::{ContextPricingTierDto, MetadataSourceDto, ModelPricingDto, ProviderPresetIdDto};

fn assert_valid_price(label: &str, field: &str, price: f64) {
    assert!(
        price.is_finite() && (0.0..=100_000.0).contains(&price),
        "{label} 的 {field} 非法：{price}"
    );
}

fn assert_valid_catalog_spec(label: &str, spec: &CatalogModelSpec) {
    assert!(
        !spec.display_name.trim().is_empty(),
        "{label} 展示名不能为空"
    );
    assert!(
        (1_024..=10_000_000).contains(&spec.context_window),
        "{label} 上下文窗口越界：{}",
        spec.context_window
    );
    if let Some(max_out) = spec.max_output_tokens {
        assert!(
            (1..=2_000_000).contains(&max_out),
            "{label} 最大输出 Token 越界：{max_out}"
        );
    }
    if let Some(pricing) = &spec.pricing {
        assert_valid_price(label, "input_per_million", pricing.input_per_million);
        assert_valid_price(label, "output_per_million", pricing.output_per_million);
        if let Some(cr) = pricing.cache_read_per_million {
            assert_valid_price(label, "cache_read_per_million", cr);
        }
        if let Some(cw) = pricing.cache_write_per_million {
            assert_valid_price(label, "cache_write_per_million", cw);
        }
        let mut prev_threshold = 0u64;
        for tier in &pricing.context_tiers {
            assert!(
                tier.above_input_tokens > prev_threshold && tier.above_input_tokens <= 10_000_000,
                "{label} 阶梯阈值未严格递增或越界：prev={prev_threshold}, cur={}",
                tier.above_input_tokens
            );
            prev_threshold = tier.above_input_tokens;
            assert_valid_price(label, "tier.input_per_million", tier.input_per_million);
            assert_valid_price(label, "tier.output_per_million", tier.output_per_million);
            if let Some(cr) = tier.cache_read_per_million {
                assert_valid_price(label, "tier.cache_read_per_million", cr);
            }
            if let Some(cw) = tier.cache_write_per_million {
                assert_valid_price(label, "tier.cache_write_per_million", cw);
            }
        }
    }
}

#[test]
fn embedded_catalog_parses_strictly_and_covers_all_presets_and_default_models() {
    let catalog = parse_embedded_catalog_strict().expect("内嵌模型目录 JSON 必须合法解析");
    assert_eq!(catalog.schema_version, 1);
    assert!(
        catalog.sources.iter().any(|s| s == "models.dev"),
        "目录来源应包含 models.dev"
    );
    assert!(
        !catalog.canonical.is_empty(),
        "跨厂商 canonical 兜底表不应为空"
    );

    for preset in PROVIDER_PRESETS {
        let key = preset_catalog_key(preset.id).expect("内置预设必须映射目录键");
        let models = catalog
            .presets
            .get(key)
            .unwrap_or_else(|| panic!("内嵌目录缺少预设桶 `{key}`"));
        assert!(!models.is_empty(), "预设桶 `{key}` 不应为空");

        for &default_model in preset.default_models {
            let meta = resolve_model_meta(preset.id, preset.protocol.into(), default_model, None);
            assert_eq!(
                meta.context_window_source,
                MetadataSourceDto::Catalog,
                "预设 `{key}` 默认模型 `{default_model}` 必须精确命中内嵌目录"
            );
            assert!(meta.context_window >= 32_768);
            assert!(meta.display_name.is_some());
            assert!(
                meta.pricing.is_some(),
                "预设 `{key}` 默认模型 `{default_model}` 应具备定价元数据"
            );
        }
    }

    // 校验所有预设桶与 canonical 条目的展示名、窗口、最大输出、基础/缓存单价与递增阶梯。
    for (bucket_name, models) in &catalog.presets {
        for (model_id, spec) in models {
            assert_valid_catalog_spec(&format!("presets.{bucket_name}/{model_id}"), spec);
        }
    }
    for (model_id, spec) in &catalog.canonical {
        assert_valid_catalog_spec(&format!("canonical/{model_id}"), spec);
    }

    // 全局单例返回与严格解析一致。
    assert_eq!(
        embedded_catalog().catalog().presets.len(),
        catalog.presets.len()
    );
}

#[test]
fn resolves_four_tier_precedence_with_field_level_merging() {
    let mut catalog = ModelCatalog {
        schema_version: 1,
        sources: vec!["test".into()],
        presets: BTreeMap::new(),
        canonical: BTreeMap::new(),
    };
    let zhipu_spec = CatalogModelSpec {
        display_name: "GLM-5.4".into(),
        context_window: 1_000_000,
        max_output_tokens: Some(131_072),
        pricing: Some(ModelPricingDto {
            input_per_million: 1.2,
            output_per_million: 4.2,
            cache_read_per_million: Some(0.3),
            cache_write_per_million: None,
            context_tiers: Vec::new(),
        }),
    };
    let dashscope_resold_spec = CatalogModelSpec {
        display_name: "GLM-5.4 (DashScope)".into(),
        context_window: 1_048_576,
        max_output_tokens: Some(131_072),
        pricing: Some(ModelPricingDto {
            input_per_million: 1.5,
            output_per_million: 4.5,
            cache_read_per_million: None,
            cache_write_per_million: None,
            context_tiers: Vec::new(),
        }),
    };
    catalog.presets.insert(
        "zhipu".into(),
        BTreeMap::from([("glm-5.4".into(), zhipu_spec.clone())]),
    );
    catalog.presets.insert(
        "dashscope".into(),
        BTreeMap::from([("glm-5.4".into(), dashscope_resold_spec)]),
    );
    catalog.canonical.insert("glm-5.4".into(), zhipu_spec);

    let index = CatalogIndex::from_catalog(catalog);

    // L2：同模型 ID 在不同预设各自命中专属目录价格与窗口。
    let zhipu_meta = index.resolve_model_meta(
        ProviderPresetIdDto::Zhipu,
        ProtocolKind::OpenAiChatCompletions,
        "glm-5.4",
        None,
    );
    assert_eq!(zhipu_meta.context_window, 1_000_000);
    assert_eq!(zhipu_meta.context_window_source, MetadataSourceDto::Catalog);
    assert_eq!(zhipu_meta.pricing_source, Some(MetadataSourceDto::Catalog));
    assert_eq!(zhipu_meta.pricing.as_ref().unwrap().input_per_million, 1.2);

    let dash_meta = index.resolve_model_meta(
        ProviderPresetIdDto::Dashscope,
        ProtocolKind::OpenAiChatCompletions,
        "GLM-5.4",
        None,
    );
    assert_eq!(dash_meta.context_window, 1_048_576);
    assert_eq!(dash_meta.pricing.as_ref().unwrap().input_per_million, 1.5);

    // L1 字段级合并：仅覆写 context_window 时仍继承目录展示名、最大输出与价格。
    let partial_override = ModelOverrideConfig {
        context_window: Some(256_000),
        ..ModelOverrideConfig::default()
    };
    let merged = index.resolve_model_meta(
        ProviderPresetIdDto::Zhipu,
        ProtocolKind::OpenAiChatCompletions,
        "glm-5.4",
        Some(&partial_override),
    );
    assert_eq!(merged.display_name.as_deref(), Some("GLM-5.4"));
    assert_eq!(merged.context_window, 256_000);
    assert_eq!(merged.context_window_source, MetadataSourceDto::Override);
    assert_eq!(merged.max_output_tokens, Some(131_072));
    assert_eq!(merged.pricing_source, Some(MetadataSourceDto::Catalog));
    assert_eq!(merged.pricing.as_ref().unwrap().input_per_million, 1.2);

    // L1 覆写平面价格时切换 pricing_source 为 Override。
    let pricing_override = ModelOverrideConfig {
        display_name: Some("内部 GLM".into()),
        pricing: Some(FlatModelPricingConfig {
            input_per_million: 0.5,
            output_per_million: 1.5,
            cache_read_per_million: Some(0.1),
            cache_write_per_million: None,
        }),
        ..ModelOverrideConfig::default()
    };
    let custom_priced = index.resolve_model_meta(
        ProviderPresetIdDto::Zhipu,
        ProtocolKind::OpenAiChatCompletions,
        "glm-5.4",
        Some(&pricing_override),
    );
    assert_eq!(custom_priced.display_name.as_deref(), Some("内部 GLM"));
    assert_eq!(custom_priced.context_window, 1_000_000);
    assert_eq!(
        custom_priced.context_window_source,
        MetadataSourceDto::Catalog
    );
    assert_eq!(
        custom_priced.pricing_source,
        Some(MetadataSourceDto::Override)
    );
    assert_eq!(
        custom_priced.pricing.as_ref().unwrap().input_per_million,
        0.5
    );

    // L3：自定义中转站携带 vendor/ 与日期后缀，命中 canonical 兜底并标记 CatalogInferred。
    let relay = index.resolve_model_meta(
        ProviderPresetIdDto::Custom,
        ProtocolKind::OpenAiChatCompletions,
        "z-ai/glm-5.4-20261123:nitro",
        None,
    );
    assert_eq!(relay.display_name.as_deref(), Some("GLM-5.4"));
    assert_eq!(relay.context_window, 1_000_000);
    assert_eq!(
        relay.context_window_source,
        MetadataSourceDto::CatalogInferred
    );
    assert_eq!(
        relay.pricing_source,
        Some(MetadataSourceDto::CatalogInferred)
    );

    // L3 老模型族表兜底：目录未收录但 agent-core 族表认识的旧模型不退化为 32k，且绝不猜价。
    let legacy = index.resolve_model_meta(
        ProviderPresetIdDto::Anthropic,
        ProtocolKind::AnthropicMessages,
        "claude-sonnet-4-5",
        None,
    );
    assert_eq!(legacy.context_window, 200_000);
    assert_eq!(
        legacy.context_window_source,
        MetadataSourceDto::CatalogInferred
    );
    assert!(legacy.pricing.is_none());
    assert!(legacy.pricing_source.is_none());

    // L4 未知私有模型回退 32_768 且标记 Default，无定价。
    let unknown = index.resolve_model_meta(
        ProviderPresetIdDto::Custom,
        ProtocolKind::OpenAiChatCompletions,
        "my-private-model-v1",
        None,
    );
    assert_eq!(unknown.context_window, DEFAULT_CONTEXT_WINDOW_TOKENS);
    assert_eq!(unknown.context_window_source, MetadataSourceDto::Default);
    assert!(unknown.display_name.is_none());
    assert!(unknown.pricing.is_none());
}

#[test]
fn resolves_openrouter_vendor_scoped_namespace_without_cross_vendor_collision() {
    let mut or_catalog = ModelCatalog {
        schema_version: 1,
        sources: vec!["test".into()],
        presets: BTreeMap::new(),
        canonical: BTreeMap::new(),
    };
    let or_spec = CatalogModelSpec {
        display_name: "Anthropic: Claude Sonnet".into(),
        context_window: 1_000_000,
        max_output_tokens: Some(128_000),
        pricing: Some(ModelPricingDto {
            input_per_million: 3.0,
            output_per_million: 15.0,
            cache_read_per_million: Some(0.3),
            cache_write_per_million: None,
            context_tiers: Vec::new(),
        }),
    };
    let native_spec = CatalogModelSpec {
        display_name: "Claude Sonnet".into(),
        context_window: 1_000_000,
        max_output_tokens: Some(128_000),
        pricing: Some(ModelPricingDto {
            input_per_million: 2.0,
            output_per_million: 10.0,
            cache_read_per_million: Some(0.2),
            cache_write_per_million: None,
            context_tiers: Vec::new(),
        }),
    };
    or_catalog.presets.insert(
        "openrouter".into(),
        BTreeMap::from([("anthropic/claude-sonnet-5".into(), or_spec)]),
    );
    or_catalog
        .canonical
        .insert("claude-sonnet-5".into(), native_spec);
    let or_index = CatalogIndex::from_catalog(or_catalog);

    let or_routed = or_index.resolve_model_meta(
        ProviderPresetIdDto::Openrouter,
        ProtocolKind::OpenAiChatCompletions,
        "anthropic/claude-sonnet-5:nitro",
        None,
    );
    assert_eq!(or_routed.pricing_source, Some(MetadataSourceDto::Catalog));
    assert_eq!(or_routed.pricing.as_ref().unwrap().input_per_million, 3.0);

    let or_other_vendor = or_index.resolve_model_meta(
        ProviderPresetIdDto::Openrouter,
        ProtocolKind::OpenAiChatCompletions,
        "mirror-vendor/claude-sonnet-5",
        None,
    );
    assert_eq!(
        or_other_vendor.pricing_source,
        Some(MetadataSourceDto::CatalogInferred)
    );
    assert_eq!(
        or_other_vendor.pricing.as_ref().unwrap().input_per_million,
        2.0
    );
}

#[test]
fn calculates_step_cost_micro_usd_with_cache_deduction_and_context_tiers() {
    let pricing = ModelPricingDto {
        input_per_million: 2.0,
        output_per_million: 10.0,
        cache_read_per_million: Some(0.2),
        cache_write_per_million: Some(2.5),
        context_tiers: vec![
            ContextPricingTierDto {
                above_input_tokens: 200_000,
                input_per_million: 4.0,
                output_per_million: 15.0,
                cache_read_per_million: Some(0.4),
                cache_write_per_million: Some(5.0),
            },
            ContextPricingTierDto {
                above_input_tokens: 500_000,
                input_per_million: 8.0,
                output_per_million: 30.0,
                cache_read_per_million: Some(0.8),
                cache_write_per_million: None,
            },
        ],
    };

    // 1. 普通档位（input_tokens = 100k <= 200k）：
    //    cache_read = 60k, cache_write = 10k -> uncached_input = 30k
    //    cost = (30k*2 + 60k*0.2 + 10k*2.5 + 20k*10) / 1M
    //         = (60_000 + 12_000 + 25_000 + 200_000) micro-USD = 297_000 ($0.297)
    let normal_usage = TokenUsage {
        input_tokens: 100_000,
        output_tokens: 20_000,
        cache_read_tokens: Some(60_000),
        cache_creation_tokens: Some(10_000),
        reasoning_tokens: Some(5_000),
        total_tokens: Some(120_000),
    };
    assert_eq!(
        calculate_step_cost_micro_usd(&pricing, &normal_usage),
        Some(297_000)
    );

    // 2. 边界刚好等于 200_000 仍走基础档（严格大于才升档）。
    let boundary_usage = TokenUsage {
        input_tokens: 200_000,
        output_tokens: 0,
        ..TokenUsage::default()
    };
    assert_eq!(
        calculate_step_cost_micro_usd(&pricing, &boundary_usage),
        Some(400_000)
    );

    // 3. 超过 200_000 命中第一阶梯（input=4, cache_read=0.4, cache_write=5, output=15）：
    //    total input = 250k, cache_read = 100k -> uncached = 150k, output = 10k
    //    cost = 150k*4 + 100k*0.4 + 10k*15 = 600_000 + 40_000 + 150_000 = 790_000
    let tier1_usage = TokenUsage {
        input_tokens: 250_000,
        output_tokens: 10_000,
        cache_read_tokens: Some(100_000),
        ..TokenUsage::default()
    };
    assert_eq!(
        calculate_step_cost_micro_usd(&pricing, &tier1_usage),
        Some(790_000)
    );

    // 3b. 超过 500_000 命中最高阶梯（input=8, cache_read=0.8, cache_write 缺失回退基础档 2.5, output=30）：
    //     total input = 600k, cache_read = 200k, cache_write = 50k -> uncached = 350k, output = 10k
    //     cost = 350k*8 + 200k*0.8 + 50k*2.5 + 10k*30 = 2_800_000 + 160_000 + 125_000 + 300_000 = 3_385_000
    let tier2_usage = TokenUsage {
        input_tokens: 600_000,
        output_tokens: 10_000,
        cache_read_tokens: Some(200_000),
        cache_creation_tokens: Some(50_000),
        ..TokenUsage::default()
    };
    assert_eq!(
        calculate_step_cost_micro_usd(&pricing, &tier2_usage),
        Some(3_385_000)
    );

    // 4. 异常网关上报 cache_read > input_tokens 时 saturating_sub 防下溢，不会 panic。
    let malformed_usage = TokenUsage {
        input_tokens: 1_000,
        output_tokens: 500,
        cache_read_tokens: Some(5_000),
        ..TokenUsage::default()
    };
    // uncached = 0, cache_read = 5000*0.2 = 1000, output = 500*10 = 5000 -> 6000
    assert_eq!(
        calculate_step_cost_micro_usd(&pricing, &malformed_usage),
        Some(6_000)
    );

    // 5. 微小单价（小数点后 6 位，如 $0.002997 / 1M）四舍五入精确。
    let tiny_pricing = ModelPricingDto {
        input_per_million: 0.059939,
        output_per_million: 0.359633,
        cache_read_per_million: Some(0.002997),
        cache_write_per_million: None,
        context_tiers: Vec::new(),
    };
    let tiny_usage = TokenUsage {
        input_tokens: 1_000,
        output_tokens: 0,
        cache_read_tokens: Some(1_000),
        ..TokenUsage::default()
    };
    assert_eq!(
        calculate_step_cost_micro_usd(&tiny_pricing, &tiny_usage),
        Some(3)
    );

    // 6. 非法单价（NaN / 负数）返回 None。
    let bad_pricing = ModelPricingDto {
        input_per_million: f64::NAN,
        output_per_million: 1.0,
        cache_read_per_million: None,
        cache_write_per_million: None,
        context_tiers: Vec::new(),
    };
    assert_eq!(
        calculate_step_cost_micro_usd(&bad_pricing, &tiny_usage),
        None
    );
}
