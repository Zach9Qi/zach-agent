//! 单轮与手动压缩期间冻结的模型计费解析器（实现 `agent_core::CostCalculator`；ADR-0027）。

use std::collections::BTreeMap;

use agent_core::{CostCalculator, ProtocolKind, TokenUsage};

use crate::dto::{FlatModelPricingDto, ModelPricingDto, ProviderPresetIdDto};
use crate::model_catalog::{calculate_step_cost_micro_usd, resolve_model_meta};
use crate::model_overrides::ModelOverrideConfig;
use crate::provider_config::ProviderProfileConfig;

/// 冻结的运行前计费快照：避免运行中途修改 `providers.json` 污染当前轮或已落盘步骤的费率。
#[derive(Debug, Clone)]
pub(super) struct RuntimeCostCalculator {
    preset: ProviderPresetIdDto,
    protocol: ProtocolKind,
    model_overrides: BTreeMap<String, ModelOverrideConfig>,
}

impl RuntimeCostCalculator {
    #[must_use]
    pub(super) fn new(
        preset: ProviderPresetIdDto,
        protocol: ProtocolKind,
        model_overrides: BTreeMap<String, ModelOverrideConfig>,
    ) -> Self {
        Self {
            preset,
            protocol,
            model_overrides,
        }
    }

    #[must_use]
    pub(super) fn from_profile(profile: &ProviderProfileConfig, protocol: ProtocolKind) -> Self {
        Self::new(profile.preset, protocol, profile.model_overrides.clone())
    }

    fn override_pricing(&self, model_id: &str) -> Option<ModelPricingDto> {
        self.model_overrides
            .get(model_id)?
            .pricing
            .as_ref()
            .map(FlatModelPricingDto::from)
            .map(ModelPricingDto::from)
    }

    fn resolve_pricing_for(
        &self,
        request_model: &str,
        effective_model: Option<&str>,
    ) -> Option<ModelPricingDto> {
        let eff = non_blank(effective_model);
        let req = non_blank(Some(request_model));

        // 1. L1 单模型定价覆写优先：先查实际生效模型（如 before_model/上游指定别名），再查请求模型别名
        if let Some(model_id) = eff
            && let Some(pricing) = self.override_pricing(model_id)
        {
            return Some(pricing);
        }
        if let Some(model_id) = req
            && Some(model_id) != eff
            && let Some(pricing) = self.override_pricing(model_id)
        {
            return Some(pricing);
        }

        // 2. L2/L3 内嵌模型目录查询（含同预设精准匹配、归一化及跨厂商 canonical 回退）
        if let Some(model_id) = eff
            && let Some(pricing) =
                resolve_model_meta(self.preset, self.protocol, model_id, None).pricing
        {
            return Some(pricing);
        }
        if let Some(model_id) = req
            && Some(model_id) != eff
        {
            return resolve_model_meta(self.preset, self.protocol, model_id, None).pricing;
        }
        None
    }
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

impl CostCalculator for RuntimeCostCalculator {
    fn calculate_cost_micro_usd(
        &self,
        request_model: &str,
        effective_model: Option<&str>,
        usage: &TokenUsage,
    ) -> Option<u64> {
        let pricing = self.resolve_pricing_for(request_model, effective_model)?;
        calculate_step_cost_micro_usd(&pricing, usage)
    }
}
