//! 协议无关的模型标识归一化与默认 API 路径前缀纯原语（见 ADR-0013 第 1 节、ADR-0021 第 3 节、ADR-0029 第 1 节）。

/// 模型标识统一最大字符数（与宿主 `validate_model` 及三协议 `list_models` 口径完全一致）。
pub const MAX_MODEL_ID_CHARS: usize = 128;

/// 协议适配器与服务商预设共享的默认接口路径前缀。
pub const DEFAULT_API_PATH_PREFIX: &str = "/v1";

/// 按 ADR-0013 统一口径归一化模型标识：先 `trim()`，过滤空串、控制字符与超长条目。
#[must_use]
pub fn normalize_model_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || trimmed.chars().count() > MAX_MODEL_ID_CHARS
    {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_API_PATH_PREFIX, MAX_MODEL_ID_CHARS, normalize_model_id};

    #[test]
    fn normalizes_model_ids_and_exposes_default_prefix_consistently() {
        assert_eq!(DEFAULT_API_PATH_PREFIX, "/v1");
        assert_eq!(
            normalize_model_id("  claude-sonnet-4-5  ").as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(normalize_model_id(""), None);
        assert_eq!(normalize_model_id("   "), None);
        assert_eq!(normalize_model_id("bad\nid"), None);
        assert_eq!(normalize_model_id("bad\tid"), None);
        assert_eq!(
            normalize_model_id(&"m".repeat(MAX_MODEL_ID_CHARS)).as_deref(),
            Some("m".repeat(MAX_MODEL_ID_CHARS).as_str())
        );
        assert_eq!(
            normalize_model_id(&"m".repeat(MAX_MODEL_ID_CHARS + 1)),
            None
        );
    }
}
