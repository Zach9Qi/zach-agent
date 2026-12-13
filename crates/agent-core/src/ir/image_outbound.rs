//! 出站图片模型长边预算解析纯函数（ADR-0031）。
//!
//! 零第三方依赖：已知 Claude 4.7+ 取 `2576`、标准 Claude 取 `1568`、已知 OpenAI 视觉模型取 `2048`，
//! 其余未知模型或未匹配规则保守取 [`DEFAULT_OUTBOUND_IMAGE_MAX_DIM`]（`2000`）。

use crate::ir::ProtocolKind;

use super::image::{DEFAULT_OUTBOUND_IMAGE_MAX_DIM, scale_dimensions_to_max_edge};

const CLAUDE_STANDARD_IMAGE_MAX_DIM: u32 = 1568;
const CLAUDE_HIGH_RES_IMAGE_MAX_DIM: u32 = 2576;
const OPENAI_VISION_IMAGE_MAX_DIM: u32 = 2048;

fn bare_model_name(model: &str) -> Option<&str> {
    let trimmed = model.trim();
    (!trimmed.is_empty()).then(|| {
        trimmed
            .rsplit('/')
            .find(|p| !p.is_empty())
            .unwrap_or(trimmed)
    })
}

fn classify_claude_vision_max_edge(bare_lower: &str) -> Option<u32> {
    let tokens: Vec<&str> = bare_lower
        .split(['-', '_', '.', '/', ':', '@'])
        .filter(|t| !t.is_empty())
        .collect();
    let idx = tokens.iter().position(|&t| t == "claude")?;
    if idx > 0 && tokens[idx - 1] != "anthropic" {
        return None;
    }
    let tail = &tokens[idx + 1..];
    for (pos, tok) in tail.iter().enumerate() {
        if let Ok(major) = tok.parse::<u32>()
            && (3..=99).contains(&major)
        {
            let minor = tail
                .get(pos + 1)
                .and_then(|next| next.parse::<u32>().ok())
                .filter(|&v| v <= 99)
                .unwrap_or(0);
            return Some(if major > 4 || (major == 4 && minor >= 7) {
                CLAUDE_HIGH_RES_IMAGE_MAX_DIM
            } else {
                CLAUDE_STANDARD_IMAGE_MAX_DIM
            });
        }
    }
    None
}

fn has_exact_or_prefix(name: &str, patterns: &[&str]) -> bool {
    patterns
        .iter()
        .any(|p| name == *p || name.starts_with(p) && name.as_bytes().get(p.len()) == Some(&b'-'))
}

fn is_known_openai_vision_model(bare_lower: &str) -> bool {
    const EXCLUDED_TOKENS: &[&str] = &[
        "audio",
        "realtime",
        "transcribe",
        "tts",
        "embedding",
        "whisper",
        "oss",
    ];
    const EXACT_OR_HYPHEN_FAMILIES: &[&str] = &[
        "gpt-4o",
        "chatgpt-4o",
        "gpt-4.1",
        "gpt-4.5",
        "gpt-4-turbo",
        "gpt-5",
        "o1-pro",
        "o3-pro",
        "o4-mini",
    ];
    let name = bare_lower.split([':', '@']).next().unwrap_or(bare_lower);
    if name
        .split(['-', '_', '.'])
        .any(|tok| EXCLUDED_TOKENS.contains(&tok))
    {
        return false;
    }
    has_exact_or_prefix(name, EXACT_OR_HYPHEN_FAMILIES)
        || name.starts_with("gpt-4-vision")
        || name.starts_with("gpt-5.")
        || matches!(name, "o1" | "o3")
        || name.starts_with("o1-202")
        || name.starts_with("o3-202")
        || name.starts_with("o3-deep-research")
}

/// 按目标协议与模型名称解析出站图片最大长边像素（ADR-0031）。
///
/// 已知 Claude 4.7+ 取 `2576`、标准 Claude 取 `1568`、已知 OpenAI 视觉模型取 `2048`；
/// 其余未知模型或未匹配规则保守取 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM`（`2000`）。
#[must_use]
pub fn outbound_image_max_edge(protocol: ProtocolKind, model: &str) -> u32 {
    let Some(bare) = bare_model_name(model) else {
        return DEFAULT_OUTBOUND_IMAGE_MAX_DIM;
    };
    let bare_lower = bare.to_ascii_lowercase();
    match protocol {
        ProtocolKind::AnthropicMessages => {
            classify_claude_vision_max_edge(&bare_lower).unwrap_or(DEFAULT_OUTBOUND_IMAGE_MAX_DIM)
        }
        ProtocolKind::OpenAiResponses | ProtocolKind::OpenAiChatCompletions => {
            if is_known_openai_vision_model(&bare_lower) {
                OPENAI_VISION_IMAGE_MAX_DIM
            } else {
                DEFAULT_OUTBOUND_IMAGE_MAX_DIM
            }
        }
    }
}

/// 统一计算单张图片送往指定协议与模型时的最终等效出站尺寸（由缩放器与 Token 估算器共用）。
#[must_use]
pub fn compute_outbound_image_dimensions(
    width: u32,
    height: u32,
    protocol: ProtocolKind,
    model: &str,
) -> (u32, u32) {
    scale_dimensions_to_max_edge(width, height, outbound_image_max_edge(protocol, model))
}
