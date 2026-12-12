//! 模型目录规格、单模型稀疏覆写、计费单价与运行期解析元数据 DTO（ADR-0027）。

use serde::{Deserialize, Serialize};

/// 面向用户手工覆写的平面计费单价 DTO（统一口径：USD / 1M tokens）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct FlatModelPricingDto {
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cache_read_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cache_write_per_million: Option<f64>,
}

/// 长上下文阶梯计费档位 DTO（单次请求总输入超过 `above_input_tokens` 时生效，USD / 1M tokens）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct ContextPricingTierDto {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub above_input_tokens: u64,
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cache_read_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cache_write_per_million: Option<f64>,
}

/// 完整模型计费单价 DTO（含可选长上下文阶梯档位，USD / 1M tokens）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct ModelPricingDto {
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cache_read_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub cache_write_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(optional, as = "Option<Vec<ContextPricingTierDto>>")
    )]
    pub context_tiers: Vec<ContextPricingTierDto>,
}

impl From<FlatModelPricingDto> for ModelPricingDto {
    fn from(value: FlatModelPricingDto) -> Self {
        Self {
            input_per_million: value.input_per_million,
            output_per_million: value.output_per_million,
            cache_read_per_million: value.cache_read_per_million,
            cache_write_per_million: value.cache_write_per_million,
            context_tiers: Vec::new(),
        }
    }
}

/// 用户在单个连接配置下对特定模型的稀疏覆写 DTO（缺省字段一律自动继承目录）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct ModelOverrideDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub pricing: Option<FlatModelPricingDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub supports_vision: Option<bool>,
}

impl ModelOverrideDto {
    /// 判断全部覆写字段均为空（校验归一化时会剔除空条目，避免落盘脏键）。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.display_name.is_none()
            && self.context_window.is_none()
            && self.max_output_tokens.is_none()
            && self.pricing.is_none()
            && self.supports_vision.is_none()
    }
}

/// 后端按“用户覆写 > 精确模型名目录 > 默认 200k”解析后下发给前端的单模型只读元数据 DTO。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct ResolvedModelMetaDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub display_name: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub context_window: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub pricing: Option<ModelPricingDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub supports_vision: Option<bool>,
}
