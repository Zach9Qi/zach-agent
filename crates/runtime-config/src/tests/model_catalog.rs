use std::collections::BTreeMap;

use agent_core::{DEFAULT_CONTEXT_WINDOW_TOKENS, TokenUsage};

use crate::model_catalog::{
    CatalogIndex, CatalogModelSpec, ModelCatalog, calculate_step_cost_micro_usd, embedded_catalog,
    parse_embedded_catalog_strict, resolve_model_meta, resolve_models,
};
use crate::model_overrides::{FlatModelPricingConfig, ModelOverrideConfig};
use crate::provider_presets::PROVIDER_PRESETS;
use runtime_dto::{ContextPricingTierDto, ModelPricingDto, ProviderPresetIdDto};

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
        let key = match preset.id {
            ProviderPresetIdDto::Anthropic => "anthropic",
            ProviderPresetIdDto::Openai => "openai",
            ProviderPresetIdDto::Deepseek => "deepseek",
            ProviderPresetIdDto::Openrouter => "openrouter",
            ProviderPresetIdDto::Moonshot => "moonshot",
            ProviderPresetIdDto::Zhipu => "zhipu",
            ProviderPresetIdDto::Dashscope => "dashscope",
            ProviderPresetIdDto::Custom => unreachable!("PROVIDER_PRESETS 不含 Custom"),
        };
        let models = catalog
            .presets
            .get(key)
            .unwrap_or_else(|| panic!("内嵌目录缺少预设桶 `{key}`"));
        assert!(!models.is_empty(), "预设桶 `{key}` 不应为空");

        for &default_model in preset.default_models {
            assert!(
                embedded_catalog()
                    .lookup_exact_spec(default_model)
                    .is_some(),
                "预设 `{key}` 默认模型 `{default_model}` 必须精确命中内嵌目录"
            );
            let meta = resolve_model_meta(default_model, None);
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

    // 内嵌目录必须包含支持与不支持视觉的真实模型，且严禁出现 JSON null。
    let raw_catalog_json = include_str!("../../data/model-catalog.generated.json");
    assert!(
        !raw_catalog_json.contains("\"supportsVision\":null")
            && !raw_catalog_json.contains("\"supportsVision\": null"),
        "model-catalog.generated.json 不得序列化 supportsVision: null"
    );
    let all_specs = catalog
        .presets
        .values()
        .flat_map(|bucket| bucket.values())
        .chain(catalog.canonical.values());
    assert!(
        all_specs.clone().any(|s| s.supports_vision == Some(true)),
        "内嵌目录应包含至少 1 个支持视觉的模型"
    );
    assert!(
        all_specs.clone().any(|s| s.supports_vision == Some(false)),
        "内嵌目录应包含至少 1 个纯文本（supportsVision=false）的模型"
    );
}

#[test]
fn resolves_provider_agnostic_exact_match_overrides_and_200k_default() {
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
        supports_vision: None,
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
        supports_vision: None,
    };
    let slash_only_spec = CatalogModelSpec {
        display_name: "Step 5".into(),
        context_window: 1_048_576,
        max_output_tokens: Some(64_000),
        pricing: Some(ModelPricingDto {
            input_per_million: 0.8,
            output_per_million: 2.4,
            cache_read_per_million: None,
            cache_write_per_million: None,
            context_tiers: Vec::new(),
        }),
        supports_vision: None,
    };
    catalog.presets.insert(
        "zhipu".into(),
        BTreeMap::from([("glm-5.4".into(), zhipu_spec.clone())]),
    );
    catalog.presets.insert(
        "dashscope".into(),
        BTreeMap::from([("glm-5.4".into(), dashscope_resold_spec)]),
    );
    let openrouter_glm_resold = CatalogModelSpec {
        display_name: "GLM-5.4 (OpenRouter)".into(),
        context_window: 512_000,
        max_output_tokens: Some(64_000),
        pricing: Some(ModelPricingDto {
            input_per_million: 2.4,
            output_per_million: 8.4,
            cache_read_per_million: None,
            cache_write_per_million: None,
            context_tiers: Vec::new(),
        }),
        supports_vision: None,
    };
    catalog.presets.insert(
        "openrouter".into(),
        BTreeMap::from([
            ("stepfun/step-5".into(), slash_only_spec),
            ("z-ai/glm-5.4".into(), openrouter_glm_resold),
        ]),
    );
    catalog.canonical.insert("glm-5.4".into(), zhipu_spec);

    let index = CatalogIndex::from_catalog(catalog);

    // 1. 服务商无关精确匹配（大小写不敏感，原生 canonical 优先于转售重复项）。
    let meta_lower = index.resolve_model_meta("glm-5.4", None);
    let meta_upper = index.resolve_model_meta("  GLM-5.4  ", None);
    let meta_prefixed = index.resolve_model_meta("z-ai/glm-5.4", None);
    assert_eq!(meta_lower, meta_upper);
    assert_eq!(meta_lower, meta_prefixed);
    assert_eq!(meta_lower.context_window, 1_000_000);
    assert_eq!(meta_lower.display_name.as_deref(), Some("GLM-5.4"));
    assert_eq!(meta_lower.pricing.as_ref().unwrap().input_per_million, 1.2);

    // 2. 仅存于聚合预设 `厂商/模型` 键的条目，带或不带厂商前缀均可精确命中。
    let step_full = index.resolve_model_meta("stepfun/step-5", None);
    let step_bare = index.resolve_model_meta("step-5", None);
    let step_relay = index.resolve_model_meta("my-relay/STEP-5", None);
    assert_eq!(step_full, step_bare);
    assert_eq!(step_full, step_relay);
    assert_eq!(step_full.context_window, 1_048_576);
    assert_eq!(step_full.pricing.as_ref().unwrap().input_per_million, 0.8);

    // 3. 字段级用户覆写优先：仅覆写 context_window 时仍继承目录展示名、最大输出与价格。
    let partial_override = ModelOverrideConfig {
        context_window: Some(256_000),
        ..ModelOverrideConfig::default()
    };
    let merged = index.resolve_model_meta("glm-5.4", Some(&partial_override));
    assert_eq!(merged.display_name.as_deref(), Some("GLM-5.4"));
    assert_eq!(merged.context_window, 256_000);
    assert_eq!(merged.max_output_tokens, Some(131_072));
    assert_eq!(merged.pricing.as_ref().unwrap().input_per_million, 1.2);

    // 4. 覆写展示名与平面单价时仍保留目录上下文窗口。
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
    let custom_priced = index.resolve_model_meta("glm-5.4", Some(&pricing_override));
    assert_eq!(custom_priced.display_name.as_deref(), Some("内部 GLM"));
    assert_eq!(custom_priced.context_window, 1_000_000);
    assert_eq!(
        custom_priced.pricing.as_ref().unwrap().input_per_million,
        0.5
    );

    // 5. 严格精确匹配边界：不做日期/标签剥离，也不做老模型族前缀猜测（如 claude-*/gpt-4*），未命中一律 200k 且无定价。
    for unmatched in [
        "z-ai/glm-5.4-20261123:nitro",
        "glm-5.4-latest",
        "claude-sonnet-4-5",
        "gpt-4",
        "gpt-4.1-mini",
        "doubao-seed-2-0-pro",
        "my-private-model-v1",
        "   ",
    ] {
        assert!(
            index.lookup_exact_spec(unmatched).is_none(),
            "未收录模型 `{unmatched}` 不应发生模糊猜测"
        );
        let fallback = index.resolve_model_meta(unmatched, None);
        assert_eq!(fallback.context_window, DEFAULT_CONTEXT_WINDOW_TOKENS);
        assert_eq!(fallback.context_window, 200_000);
        assert!(fallback.display_name.is_none());
        assert!(fallback.pricing.is_none());
    }
}

#[test]
fn resolves_distinct_vendor_scoped_entries_and_batch_helper() {
    let mut catalog = ModelCatalog {
        schema_version: 1,
        sources: vec!["test".into()],
        presets: BTreeMap::new(),
        canonical: BTreeMap::new(),
    };
    let ant_spec = CatalogModelSpec {
        display_name: "Ling 3.2 Air (Ant)".into(),
        context_window: 1_048_576,
        max_output_tokens: Some(65_536),
        pricing: None,
        supports_vision: None,
    };
    let inc_spec = CatalogModelSpec {
        display_name: "Ling 3.2 Air (Inclusion)".into(),
        context_window: 262_144,
        max_output_tokens: Some(65_536),
        pricing: None,
        supports_vision: None,
    };
    catalog.presets.insert(
        "dashscope".into(),
        BTreeMap::from([("antdigital/ling-3.2-air".into(), ant_spec)]),
    );
    catalog.presets.insert(
        "openrouter".into(),
        BTreeMap::from([("inclusionai/ling-3.2-air".into(), inc_spec)]),
    );
    let index = CatalogIndex::from_catalog(catalog);

    // 非 canonical 模型按完整 `厂商/模型` 键可精确区分，裸名按确定性优先级（openrouter > dashscope）落库。
    assert_eq!(
        index
            .resolve_model_meta("antdigital/ling-3.2-air", None)
            .context_window,
        1_048_576
    );
    assert_eq!(
        index
            .resolve_model_meta("inclusionai/ling-3.2-air", None)
            .context_window,
        262_144
    );
    assert_eq!(
        index
            .resolve_model_meta("ling-3.2-air", None)
            .context_window,
        262_144
    );

    // 批量解析全局入口去重且套用覆写。
    let overrides = BTreeMap::from([(
        "unknown-custom".to_owned(),
        ModelOverrideConfig {
            context_window: Some(512_000),
            ..ModelOverrideConfig::default()
        },
    )]);
    let batch = resolve_models(
        ["gpt-5", "gpt-5", "unknown-custom", "doubao-unknown"],
        &overrides,
    );
    assert_eq!(batch.len(), 3);
    assert_eq!(batch["gpt-5"].context_window, 400_000);
    assert_eq!(batch["unknown-custom"].context_window, 512_000);
    assert_eq!(batch["doubao-unknown"].context_window, 200_000);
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

#[test]
fn has_known_context_window_distinguishes_catalog_and_override_from_fallback() {
    let mut catalog = ModelCatalog::default();
    catalog.canonical.insert(
        "gpt-4o".into(),
        CatalogModelSpec {
            display_name: "GPT-4o".into(),
            context_window: 128_000,
            max_output_tokens: Some(16_384),
            pricing: None,
            supports_vision: None,
        },
    );
    let index = CatalogIndex::from_catalog(catalog);

    assert!(index.has_known_context_window("gpt-4o", None));
    assert!(index.has_known_context_window("openai/GPT-4o", None));
    assert!(!index.has_known_context_window("custom-unknown-model", None));

    let pricing_only = ModelOverrideConfig {
        display_name: Some("自定义别名".into()),
        ..ModelOverrideConfig::default()
    };
    assert!(!index.has_known_context_window("custom-unknown-model", Some(&pricing_only)));

    let with_window = ModelOverrideConfig {
        context_window: Some(64_000),
        ..ModelOverrideConfig::default()
    };
    assert!(index.has_known_context_window("custom-unknown-model", Some(&with_window)));
}

#[test]
fn resolves_supports_vision_with_override_catalog_and_unknown_precedence() {
    let mut catalog = ModelCatalog::default();
    catalog.canonical.insert(
        "vision-model".into(),
        CatalogModelSpec {
            display_name: "Vision Model".into(),
            context_window: 128_000,
            max_output_tokens: None,
            pricing: None,
            supports_vision: Some(true),
        },
    );
    catalog.canonical.insert(
        "text-only-model".into(),
        CatalogModelSpec {
            display_name: "Text Only".into(),
            context_window: 128_000,
            max_output_tokens: None,
            pricing: None,
            supports_vision: Some(false),
        },
    );
    catalog.canonical.insert(
        "unknown-modality-model".into(),
        CatalogModelSpec {
            display_name: "Unknown Modality".into(),
            context_window: 128_000,
            max_output_tokens: None,
            pricing: None,
            supports_vision: None,
        },
    );
    let index = CatalogIndex::from_catalog(catalog);

    // L2 目录继承与 L3 未知回落 None
    assert_eq!(
        index
            .resolve_model_meta("vision-model", None)
            .supports_vision,
        Some(true)
    );
    assert_eq!(
        index
            .resolve_model_meta("text-only-model", None)
            .supports_vision,
        Some(false)
    );
    assert_eq!(
        index
            .resolve_model_meta("unknown-modality-model", None)
            .supports_vision,
        None
    );
    assert_eq!(
        index
            .resolve_model_meta("not-in-catalog", None)
            .supports_vision,
        None
    );

    // L1 用户覆写优先于 L2 目录（含 Some(false) 覆盖 Some(true) 与 Some(true) 覆盖 Some(false)/None）
    let disable_vision = ModelOverrideConfig {
        supports_vision: Some(false),
        ..ModelOverrideConfig::default()
    };
    assert_eq!(
        index
            .resolve_model_meta("vision-model", Some(&disable_vision))
            .supports_vision,
        Some(false)
    );

    let enable_vision = ModelOverrideConfig {
        supports_vision: Some(true),
        ..ModelOverrideConfig::default()
    };
    assert_eq!(
        index
            .resolve_model_meta("text-only-model", Some(&enable_vision))
            .supports_vision,
        Some(true)
    );
    assert_eq!(
        index
            .resolve_model_meta("not-in-catalog", Some(&enable_vision))
            .supports_vision,
        Some(true)
    );

    // 仅覆写 contextWindow 时仍继承目录 supports_vision
    let window_only = ModelOverrideConfig {
        context_window: Some(64_000),
        ..ModelOverrideConfig::default()
    };
    assert_eq!(
        index
            .resolve_model_meta("vision-model", Some(&window_only))
            .supports_vision,
        Some(true)
    );
}
