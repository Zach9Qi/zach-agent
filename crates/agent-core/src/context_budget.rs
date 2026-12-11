//! 模型上下文窗口静态族表、显式覆写解析与小窗口感知可用输入预算公式（ADR-0025 第 1 节）。
//!
//! 零外部运行时依赖，下沉至 `agent-core` 以便无头运行时与各类上下文插件共享单一真相源。

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::ir::ProtocolKind;

/// 未知或自定义模型的保守默认上下文窗口大小（tokens）。
pub const DEFAULT_CONTEXT_WINDOW_TOKENS: u64 = 32_768;
/// 默认模型输出预留 tokens。
pub const DEFAULT_OUTPUT_RESERVE_TOKENS: u64 = 4_096;
/// 默认安全余量 tokens（吸收估算误差与协议封装波动）。
pub const DEFAULT_SAFETY_MARGIN_TOKENS: u64 = 1_024;
/// 默认最大预留比例上限（百分比，防止小窗口被预留吃光）。
pub const DEFAULT_MAX_RESERVE_PERCENT: u8 = 25;
/// 允许配置的最大预留比例钳位上限（百分比）。
pub const MAX_ALLOWED_RESERVE_PERCENT: u8 = 90;
/// 默认自动压缩触发阈值百分比（85%）。
pub const DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT: u8 = 85;
/// 自动压缩触发阈值允许下限（百分比，50%）。
pub const MIN_AUTO_COMPACT_THRESHOLD_PERCENT: u8 = 50;
/// 自动压缩触发阈值允许上限（百分比，85%，遵循“仅可提前”原则）。
pub const MAX_AUTO_COMPACT_THRESHOLD_PERCENT: u8 = 85;

/// 上下文预算配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudgetConfig {
    /// 未显式传入 `ContextInput.max_context_tokens` 时采用的默认总窗口。
    pub default_context_window: u64,
    /// 为模型输出预留的 tokens。
    pub output_reserve_tokens: u64,
    /// 额外安全余量 tokens。
    pub safety_margin_tokens: u64,
    /// 预留占总窗口的最高百分比上限（超过 `90` 自动钳位至 `90`）。
    pub max_reserve_percent: u8,
}

impl Default for ContextBudgetConfig {
    fn default() -> Self {
        Self {
            default_context_window: DEFAULT_CONTEXT_WINDOW_TOKENS,
            output_reserve_tokens: DEFAULT_OUTPUT_RESERVE_TOKENS,
            safety_margin_tokens: DEFAULT_SAFETY_MARGIN_TOKENS,
            max_reserve_percent: DEFAULT_MAX_RESERVE_PERCENT,
        }
    }
}

/// 规范化目录查询用模型键：去空白转小写、取最后一个 `/` 非空段、剥离厂商与区域前缀、
/// 去除 `@`/`:` 标签，并循环剥离尾部 `-latest` / `-YYYY-MM-DD` / `-YYYYMMDD` 后缀。
#[must_use]
pub fn normalize_catalog_model_key(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return String::new();
    }

    let segment = if lower.contains('/') {
        lower
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or("")
    } else {
        lower.as_str()
    };

    // 兼容 Bedrock 区域前缀（如 `us.anthropic.claude-...`）与厂商前缀（`anthropic.`/`openai.`）。
    let without_region = strip_region_vendor_prefix(segment);
    let without_vendor = without_region
        .strip_prefix("anthropic.")
        .or_else(|| without_region.strip_prefix("openai."))
        .unwrap_or(without_region);

    let stem = without_vendor
        .split(['@', ':'])
        .next()
        .unwrap_or(without_vendor);

    strip_trailing_channel_and_dates(stem).to_owned()
}

fn strip_region_vendor_prefix(name: &str) -> &str {
    for region in ["us.", "eu.", "ap.", "apac.", "global."] {
        if let Some(rest) = name.strip_prefix(region)
            && (rest.starts_with("anthropic.") || rest.starts_with("openai."))
        {
            return rest;
        }
    }
    name
}

fn strip_trailing_channel_and_dates(mut name: &str) -> &str {
    loop {
        if let Some(stripped) = name.strip_suffix("-latest") {
            name = stripped;
            continue;
        }
        if let Some(stripped) = strip_hyphen_yyyy_mm_dd(name) {
            name = stripped;
            continue;
        }
        if let Some(stripped) = strip_hyphen_yyyymmdd(name) {
            name = stripped;
            continue;
        }
        return name;
    }
}

fn strip_hyphen_yyyy_mm_dd(name: &str) -> Option<&str> {
    let bytes = name.as_bytes();
    if bytes.len() <= 11 {
        return None;
    }
    let start = bytes.len() - 11;
    let tail = &bytes[start..];
    let matches_pattern = tail[0] == b'-'
        && tail[1..5].iter().all(u8::is_ascii_digit)
        && tail[5] == b'-'
        && tail[6..8].iter().all(u8::is_ascii_digit)
        && tail[8] == b'-'
        && tail[9..11].iter().all(u8::is_ascii_digit);
    matches_pattern.then(|| &name[..start])
}

fn strip_hyphen_yyyymmdd(name: &str) -> Option<&str> {
    let bytes = name.as_bytes();
    if bytes.len() <= 9 {
        return None;
    }
    let start = bytes.len() - 9;
    let tail = &bytes[start..];
    let matches_pattern = tail[0] == b'-' && tail[1..9].iter().all(u8::is_ascii_digit);
    matches_pattern.then(|| &name[..start])
}

/// 按协议与模型标识在内置静态模型族表中查找总上下文窗口大小（tokens）。
///
/// 未命中任何已知模型族或输入为空串时返回 `None`。
#[must_use]
pub fn lookup_model_context_window(protocol: ProtocolKind, model: &str) -> Option<u64> {
    // 网关与中转站允许任意协议承载跨厂商模型，因此优先按规范化模型族查表，
    // 协议参数保留给未来协议级覆盖而不强行按协议猜大窗口。
    let _ = protocol;
    let name = normalize_catalog_model_key(model);
    if name.is_empty() {
        return None;
    }

    // 1. Anthropic 系列（先具体后宽泛：`claude-2` / `2.0` / `instant` 100k，其余 `claude-*` 200k）
    if name == "claude-2"
        || name == "claude-2.0"
        || name.starts_with("claude-2.0-")
        || name.starts_with("claude-instant")
    {
        return Some(100_000);
    }
    if name.starts_with("claude-") {
        return Some(200_000);
    }

    // 2. OpenAI 系列（先具体版本后宽泛前缀）
    if name.starts_with("gpt-4.1") {
        return Some(1_000_000);
    }
    if name.starts_with("gpt-5-chat") {
        return Some(128_000);
    }
    if name.starts_with("gpt-5") {
        return Some(400_000);
    }
    if name.starts_with("gpt-4o")
        || name.starts_with("chatgpt-4o")
        || name.starts_with("gpt-4-turbo")
        || name.starts_with("gpt-4-1106")
        || name.starts_with("gpt-4-0125")
        || name.starts_with("gpt-4-vision")
        || name.starts_with("gpt-oss")
    {
        return Some(128_000);
    }
    if name.starts_with("gpt-4-32k") {
        return Some(32_768);
    }
    if name == "gpt-4" || name.starts_with("gpt-4-0314") || name.starts_with("gpt-4-0613") {
        return Some(8_192);
    }
    if name.starts_with("gpt-3.5") {
        return Some(16_384);
    }
    if name.starts_with("o1-preview") || name.starts_with("o1-mini") {
        return Some(128_000);
    }
    if name == "o1"
        || name.starts_with("o1-")
        || name == "o3"
        || name.starts_with("o3-")
        || name.starts_with("o4-mini")
        || name.starts_with("codex-mini")
    {
        return Some(200_000);
    }

    // 3. 第三方常见模型族
    if name.starts_with("gemini-1.5")
        || name.starts_with("gemini-2.0")
        || name.starts_with("gemini-2.5")
        || name.starts_with("qwen-long")
    {
        return Some(1_000_000);
    }
    if name.starts_with("qwen-max")
        || name.starts_with("mistral-small")
        || name.starts_with("mixtral")
        || name.starts_with("moonshot-v1-32k")
    {
        return Some(32_768);
    }
    if name.starts_with("moonshot-v1-128k")
        || name.starts_with("deepseek-")
        || name == "deepseek"
        || name.starts_with("qwen3")
        || name.starts_with("qwen-3")
        || name.starts_with("qwen2.5")
        || name.starts_with("qwen-2.5")
        || name.starts_with("qwen-plus")
        || name.starts_with("qwen-turbo")
        || name.starts_with("qwq")
        || name.starts_with("glm-4")
        || name.starts_with("kimi")
        || name.starts_with("minimax")
        || name.starts_with("abab")
        || name.starts_with("llama-3.1")
        || name.starts_with("llama-3.2")
        || name.starts_with("llama-3.3")
        || name.starts_with("llama-4")
        || name.starts_with("mistral-large")
        || name.starts_with("codestral")
    {
        return Some(128_000);
    }
    if name.starts_with("moonshot-v1-8k") || name.starts_with("llama-3") {
        return Some(8_192);
    }

    None
}

/// 按协议与模型标识解析模型总上下文窗口大小（tokens）。
///
/// 未知模型或空串回落至保守默认值 [`DEFAULT_CONTEXT_WINDOW_TOKENS`]。
#[must_use]
pub fn resolve_model_context_window(protocol: ProtocolKind, model: &str) -> u64 {
    lookup_model_context_window(protocol, model).unwrap_or(DEFAULT_CONTEXT_WINDOW_TOKENS)
}

/// 按“显式覆写 > 静态模型族表 > 保守默认值 (`32_768`)”解析生效上下文窗口大小（tokens）。
#[must_use]
pub fn resolve_effective_context_window(
    protocol: ProtocolKind,
    model: &str,
    custom_override: Option<u64>,
) -> u64 {
    custom_override.unwrap_or_else(|| resolve_model_context_window(protocol, model))
}

/// 计算在 `max_reserve_percent` 与至少保留 1 个输入 Token 约束下的总预留封顶值。
fn reserve_cap(context_window: u64, config: &ContextBudgetConfig) -> u64 {
    let cap_percent = u128::from(config.max_reserve_percent.min(MAX_ALLOWED_RESERVE_PERCENT));
    let cap_u128 = (u128::from(context_window) * cap_percent) / 100;
    let cap = u64::try_from(cap_u128).unwrap_or(u64::MAX);
    cap.min(context_window.saturating_sub(1))
}

/// 根据模型总上下文窗口与预留配置，计算可用于输入的有效预算（tokens）。
///
/// 扣减额受 `window * min(max_reserve_percent, 90) / 100` 封顶且至少为输入保留 1 token，
/// 避免小窗口配置下预留额直接把有效预算清零。
pub fn compute_input_budget(
    context_window: u64,
    config: &ContextBudgetConfig,
) -> Result<u64, CoreError> {
    if context_window == 0 {
        return Err(CoreError::InvalidInput {
            message: "上下文窗口大小必须大于 0".into(),
        });
    }

    let cap = reserve_cap(context_window, config);
    let desired = config
        .output_reserve_tokens
        .saturating_add(config.safety_margin_tokens);
    let effective_reserve = desired.min(cap);

    Ok(context_window - effective_reserve)
}

/// 根据模型总上下文窗口与预留配置，计算实际可分配给模型输出的最大 Token 数（结果至少为 1）。
///
/// 与 [`compute_input_budget`] 共用同一封顶算法：扣除安全余量后受总预留封顶限制，
/// 保证在窗口充足时满足 `输入预算 + effective_output_tokens + safety_margin ≤ context_window`。
#[must_use]
pub fn effective_output_tokens(context_window: u64, config: &ContextBudgetConfig) -> u64 {
    let cap = reserve_cap(context_window, config);
    let max_output = cap.saturating_sub(config.safety_margin_tokens);
    config.output_reserve_tokens.min(max_output).max(1)
}

/// 单一字符计数到 Token 数的确定性估算公式（ASCII 每 4 字符向上取整计 1 token，非 ASCII 每字符计 2 tokens）。
#[must_use]
pub const fn tokens_from_char_counts(ascii_chars: u64, non_ascii_chars: u64) -> u64 {
    ascii_chars
        .div_ceil(4)
        .saturating_add(non_ascii_chars.saturating_mul(2))
}

/// 估算纯文本的确定性 Token 数（供上下文管理与内置工具预算上限单源共用）。
#[must_use]
pub fn estimate_text_tokens(text: &str) -> u64 {
    let mut ascii_chars: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars = ascii_chars.saturating_add(1);
        } else {
            non_ascii_chars = non_ascii_chars.saturating_add(1);
        }
    }
    tokens_from_char_counts(ascii_chars, non_ascii_chars)
}
