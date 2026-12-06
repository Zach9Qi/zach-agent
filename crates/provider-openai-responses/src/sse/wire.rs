//! OpenAI Responses SSE Wire DTO、null 兼容反序列化与纯数据映射函数。

use agent_core::{PartialUsage, StopReason};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// 将显式 JSON `null` 反序列化为目标类型默认值，兼容各类网关的宽松输出。
pub(super) fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
pub(super) struct ResponseEnvelopePayload {
    #[serde(default)]
    pub(super) response: Option<WireResponseObject>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WireResponseObject {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) output: Vec<WireOutputSummary>,
    #[serde(default)]
    pub(super) usage: Option<WireUsage>,
    #[serde(default)]
    pub(super) incomplete_details: Option<WireIncompleteDetails>,
    #[serde(default)]
    pub(super) error: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct WireOutputSummary {
    #[serde(rename = "type", default)]
    pub(super) kind: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WireIncompleteDetails {
    #[serde(default)]
    pub(super) reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WireUsage {
    #[serde(default)]
    pub(super) input_tokens: Option<u64>,
    #[serde(default)]
    pub(super) output_tokens: Option<u64>,
    #[serde(default)]
    pub(super) total_tokens: Option<u64>,
    #[serde(default)]
    pub(super) input_tokens_details: Option<WireInputTokensDetails>,
    #[serde(default)]
    pub(super) output_tokens_details: Option<WireOutputTokensDetails>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WireInputTokensDetails {
    #[serde(default)]
    pub(super) cached_tokens: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WireOutputTokensDetails {
    #[serde(default)]
    pub(super) reasoning_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OutputItemEventPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) output_index: u32,
    pub(super) item: WireOutputItem,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WireOutputItem {
    #[serde(rename = "type", default)]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) call_id: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) arguments: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) summary: Vec<WireSummaryPart>,
    #[serde(default)]
    pub(super) encrypted_content: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) content: Vec<WireContentPart>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WireSummaryPart {
    #[serde(rename = "type", default)]
    pub(super) kind: Option<String>,
    #[serde(default)]
    pub(super) text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ContentPartEventPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) content_index: u32,
    pub(super) part: WireContentPart,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct WireContentPart {
    #[serde(rename = "type", default)]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OutputTextDeltaPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) content_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) delta: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct OutputTextDonePayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) content_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) text: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct FunctionCallArgsDeltaPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) delta: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct FunctionCallArgsDonePayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) arguments: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct ReasoningSummaryDeltaPayload {
    #[serde(default)]
    pub(super) item_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) output_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) summary_index: u32,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub(super) delta: String,
}

pub(super) fn join_summary_parts(parts: &[WireSummaryPart]) -> String {
    let mut texts = Vec::new();
    for part in parts {
        if part.kind.as_deref().is_none_or(|k| k == "summary_text")
            && let Some(text) = part.text.as_deref().filter(|t| !t.is_empty())
        {
            texts.push(text);
        }
    }
    texts.join("\n")
}

pub(super) fn normalize_usage(usage: WireUsage) -> Option<PartialUsage> {
    let cache_read_tokens = usage.input_tokens_details.and_then(|d| d.cached_tokens);
    let reasoning_tokens = usage.output_tokens_details.and_then(|d| d.reasoning_tokens);
    let partial = PartialUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens,
        cache_creation_tokens: None,
        reasoning_tokens,
        total_tokens: usage.total_tokens,
    };
    let has_any = partial.input_tokens.is_some()
        || partial.output_tokens.is_some()
        || partial.cache_read_tokens.is_some()
        || partial.reasoning_tokens.is_some()
        || partial.total_tokens.is_some();
    has_any.then_some(partial)
}

pub(super) fn map_incomplete_reason(reason: Option<&str>) -> StopReason {
    match reason {
        Some("max_output_tokens") => StopReason::MaxTokens,
        Some("content_filter") => StopReason::ContentFilter,
        Some(other) => StopReason::Other(other.to_owned()),
        None => StopReason::Other("incomplete".to_owned()),
    }
}

pub(super) fn is_retryable_error_code(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            "rate_limit_exceeded"
                | "rate_limit_error"
                | "server_error"
                | "overloaded"
                | "overloaded_error"
                | "model_overloaded"
                | "too_many_requests"
                | "timeout"
                | "timeout_error"
                | "service_unavailable"
                | "api_error"
        )
    )
}
