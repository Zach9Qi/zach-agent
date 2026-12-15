//! 三协议模型适配器共享的请求基础校验与出站内容块编码辅助。

use agent_core::{
    CoreError, ImageSource, ModelRequest, PromptCachePolicy, PromptCacheTtl, ToolImageRef,
    ToolResultContent,
};
use serde::Serialize;
use serde_json::{Map, Value};

/// OpenAI 官方 API 的提示词缓存保留参数指令（供 Responses 与官方 Chat 适配器共享，ADR-0033 第 2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiCacheRetentionDirective {
    /// 不发送保留参数（禁用缓存、非官方网关、不支持模型或新一代模型使用默认 30m）。
    None,
    /// 发送 `prompt_cache_retention: "24h"`（免费 24h 模型族：`gpt-4.1*`、`gpt-5`、`gpt-5.1*`..`gpt-5.5*`）。
    Retention24h,
    /// 发送 `prompt_cache_options: { "ttl": "12h" }`（`gpt-5.6*`、`gpt-6*` 族系且启用 `Extended`）。
    OptionsTtl12h,
}

/// OpenAI 新一代模型 `prompt_cache_options` 线协议载荷。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OpenAiWirePromptCacheOptions {
    pub ttl: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenAiRetentionFamily {
    Free24h,
    PaidOptionsTtl,
    Unsupported,
}

fn strip_vendor_and_tag(model: &str) -> String {
    let lower = model.trim().to_ascii_lowercase();
    let bare = lower
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(&lower);
    bare.split([':', '@']).next().unwrap_or(bare).to_owned()
}

fn matches_exact_or_hyphen(bare: &str, prefix: &str) -> bool {
    bare == prefix
        || bare
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('-'))
}

fn classify_openai_retention_family(model: &str) -> OpenAiRetentionFamily {
    let bare = strip_vendor_and_tag(model);
    if matches_exact_or_hyphen(&bare, "gpt-4.1") || matches_exact_or_hyphen(&bare, "gpt-5") {
        return OpenAiRetentionFamily::Free24h;
    }
    let Some(after_gpt) = bare.strip_prefix("gpt-") else {
        return OpenAiRetentionFamily::Unsupported;
    };
    let major_digits_len = after_gpt.bytes().take_while(u8::is_ascii_digit).count();
    if major_digits_len == 0 {
        return OpenAiRetentionFamily::Unsupported;
    }
    let Ok(major) = after_gpt[..major_digits_len].parse::<u32>() else {
        return OpenAiRetentionFamily::Unsupported;
    };
    let rest = &after_gpt[major_digits_len..];

    if major == 5 {
        let Some(after_dot) = rest.strip_prefix('.') else {
            return OpenAiRetentionFamily::Unsupported;
        };
        let minor_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if minor_len == 0 {
            return OpenAiRetentionFamily::Unsupported;
        }
        let tail = &after_dot[minor_len..];
        if !tail.is_empty() && !tail.starts_with('-') {
            return OpenAiRetentionFamily::Unsupported;
        }
        let Ok(minor) = after_dot[..minor_len].parse::<u32>() else {
            return OpenAiRetentionFamily::Unsupported;
        };
        return match minor {
            1..=5 => OpenAiRetentionFamily::Free24h,
            6.. => OpenAiRetentionFamily::PaidOptionsTtl,
            _ => OpenAiRetentionFamily::Unsupported,
        };
    }

    if major >= 6 {
        if rest.is_empty() || rest.starts_with('-') {
            return OpenAiRetentionFamily::PaidOptionsTtl;
        }
        if let Some(after_dot) = rest.strip_prefix('.') {
            let minor_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
            if minor_len > 0 {
                let tail = &after_dot[minor_len..];
                if tail.is_empty() || tail.starts_with('-') {
                    return OpenAiRetentionFamily::PaidOptionsTtl;
                }
            }
        }
    }

    OpenAiRetentionFamily::Unsupported
}

/// 按模型家族、缓存策略与端点能力决定是否发送 OpenAI 扩展缓存保留参数（零 HTTP 400 风险）。
#[must_use]
pub fn resolve_openai_cache_retention(
    model: &str,
    policy: PromptCachePolicy,
    supports_cache_params: bool,
) -> OpenAiCacheRetentionDirective {
    if !supports_cache_params {
        return OpenAiCacheRetentionDirective::None;
    }
    let Some(ttl) = policy.enabled_ttl() else {
        return OpenAiCacheRetentionDirective::None;
    };
    match classify_openai_retention_family(model) {
        OpenAiRetentionFamily::Free24h => OpenAiCacheRetentionDirective::Retention24h,
        OpenAiRetentionFamily::PaidOptionsTtl => match ttl {
            PromptCacheTtl::Extended => OpenAiCacheRetentionDirective::OptionsTtl12h,
            PromptCacheTtl::Default => OpenAiCacheRetentionDirective::None,
        },
        OpenAiRetentionFamily::Unsupported => OpenAiCacheRetentionDirective::None,
    }
}

/// 将保留指令投影为 `(prompt_cache_retention, prompt_cache_options)` 线协议字段对。
#[must_use]
pub const fn openai_retention_wire_fields(
    directive: OpenAiCacheRetentionDirective,
) -> (Option<&'static str>, Option<OpenAiWirePromptCacheOptions>) {
    match directive {
        OpenAiCacheRetentionDirective::None => (None, None),
        OpenAiCacheRetentionDirective::Retention24h => (Some("24h"), None),
        OpenAiCacheRetentionDirective::OptionsTtl12h => {
            (None, Some(OpenAiWirePromptCacheOptions { ttl: "12h" }))
        }
    }
}

/// 校验所有协议共同的 `ModelRequest` 基础字段：`model` 非空、`max_tokens` 非 0、`temperature` 有限。
pub fn validate_request_basics(request: &ModelRequest) -> Result<(), CoreError> {
    if request.model.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: "模型名称不能为空".into(),
        });
    }
    if request.max_tokens == Some(0) {
        return Err(CoreError::InvalidInput {
            message: "max_tokens 必须大于 0".into(),
        });
    }
    if let Some(temp) = request.temperature
        && !temp.is_finite()
    {
        return Err(CoreError::InvalidInput {
            message: "temperature 必须为有限数值".into(),
        });
    }
    Ok(())
}

/// 将 `ImageSource` 编码为 OpenAI 协议家族使用的 `data:` URL 或直连 URL 字符串。
#[must_use]
pub fn encode_image_url(source: &ImageSource) -> String {
    match source {
        ImageSource::Base64 { media_type, data } => {
            format!("data:{media_type};base64,{data}")
        }
        ImageSource::Url { url } => url.clone(),
    }
}

/// 校验并归一化 `ToolUse.input` 为 JSON 对象（`Null` 归一化为 `{}`，其余非对象报错）。
pub fn normalize_tool_use_input_value(name: &str, input: &Value) -> Result<Value, CoreError> {
    match input {
        Value::Object(_) => Ok(input.clone()),
        Value::Null => Ok(Value::Object(Map::new())),
        _ => Err(CoreError::InvalidInput {
            message: format!("工具调用 `{name}` 的 input 必须为 JSON 对象"),
        }),
    }
}

/// 校验 `ToolUse.input` 为 JSON 对象（或 `Null` 归一化为 `"{}"`）并序列化为 JSON 字符串。
pub fn serialize_tool_use_arguments(name: &str, input: &Value) -> Result<String, CoreError> {
    match input {
        Value::Object(_) => serde_json::to_string(input).map_err(|err| CoreError::Internal {
            message: format!("序列化工具 `{name}` 参数失败: {err}"),
        }),
        Value::Null => Ok("{}".to_owned()),
        _ => Err(CoreError::InvalidInput {
            message: format!("工具调用 `{name}` 的 input 必须为 JSON 对象"),
        }),
    }
}

/// 禁止未水化的用户图片引用绕过 `ImageHydrationHook` 直接进入任意协议出站负载。
#[must_use]
pub fn unhydrated_image_ref_error(sha256: &str) -> CoreError {
    CoreError::Internal {
        message: format!("未水化的 ImageRef 不允许直接发送至模型: sha256={sha256}"),
    }
}

/// 禁止未水化的工具图片引用绕过 `ImageHydrationHook` 直接进入任意协议出站负载。
#[must_use]
pub fn unhydrated_tool_image_ref_error(img_ref: &ToolImageRef) -> CoreError {
    CoreError::Internal {
        message: format!(
            "未水化的工具图片引用不允许直接发送至模型: sha256:{}",
            img_ref.sha256
        ),
    }
}

/// 将 `ToolResult` 文本与图片内容块拼接为纯文本（图片降级为 `[image omitted: ...]` 占位，错误前缀 `[tool_error]\n`）。
#[must_use]
pub fn render_tool_result_text(content: &[ToolResultContent], is_error: bool) -> String {
    let mut segments = Vec::with_capacity(content.len());
    for item in content {
        match item {
            ToolResultContent::Text(text) => {
                if !text.is_empty() {
                    segments.push(text.clone());
                }
            }
            ToolResultContent::Image(ImageSource::Base64 { media_type, .. }) => {
                segments.push(format!("[image omitted: {media_type}]"));
            }
            ToolResultContent::Image(ImageSource::Url { .. }) => {
                segments.push("[image omitted: url]".to_owned());
            }
            ToolResultContent::ImageRef(img_ref) => {
                segments.push(format!(
                    "[image omitted: {} ({}x{})]",
                    img_ref.media_type, img_ref.width, img_ref.height
                ));
            }
        }
    }
    let joined = segments.join("\n");
    if is_error {
        format!("[tool_error]\n{joined}")
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use agent_core::{
        CoreError, ImageSource, ModelRequest, PromptCachePolicy, ToolImageRef, ToolResultContent,
    };
    use serde_json::json;

    use super::{
        encode_image_url, normalize_tool_use_input_value, render_tool_result_text,
        serialize_tool_use_arguments, validate_request_basics,
    };

    fn base_request() -> ModelRequest {
        ModelRequest {
            model: "test-model".into(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_tokens: Some(128),
            temperature: Some(0.5),
            stop_sequences: Vec::new(),
            reasoning: None,
            cache_policy: PromptCachePolicy::default(),
        }
    }

    #[test]
    fn validates_request_basics_and_rejects_empty_model_zero_max_or_non_finite_temp() {
        assert!(validate_request_basics(&base_request()).is_ok());

        let mut bad_model = base_request();
        bad_model.model = "   ".into();
        assert!(matches!(
            validate_request_basics(&bad_model),
            Err(CoreError::InvalidInput { .. })
        ));

        let mut zero_max = base_request();
        zero_max.max_tokens = Some(0);
        assert!(matches!(
            validate_request_basics(&zero_max),
            Err(CoreError::InvalidInput { .. })
        ));

        for bad_temp in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut req = base_request();
            req.temperature = Some(bad_temp);
            assert!(matches!(
                validate_request_basics(&req),
                Err(CoreError::InvalidInput { .. })
            ));
        }
    }

    #[test]
    fn encodes_image_urls_tool_inputs_and_tool_result_text() {
        assert_eq!(
            encode_image_url(&ImageSource::Base64 {
                media_type: "image/png".into(),
                data: "AAAA".into(),
            }),
            "data:image/png;base64,AAAA"
        );
        assert_eq!(
            encode_image_url(&ImageSource::Url {
                url: "https://example.com/a.png".into(),
            }),
            "https://example.com/a.png"
        );

        assert_eq!(
            normalize_tool_use_input_value("t", &json!(null)).unwrap(),
            json!({})
        );
        assert_eq!(
            serialize_tool_use_arguments("t", &json!(null)).unwrap(),
            "{}"
        );
        assert_eq!(
            serialize_tool_use_arguments("t", &json!({"a": 1})).unwrap(),
            "{\"a\":1}"
        );
        assert!(matches!(
            normalize_tool_use_input_value("t", &json!([1, 2])),
            Err(CoreError::InvalidInput { .. })
        ));
        assert!(matches!(
            serialize_tool_use_arguments("t", &json!("raw")),
            Err(CoreError::InvalidInput { .. })
        ));

        let rendered = render_tool_result_text(
            &[
                ToolResultContent::Text(String::new()),
                ToolResultContent::Text("ok".into()),
                ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/webp".into(),
                    data: "xyz".into(),
                }),
                ToolResultContent::Image(ImageSource::Url {
                    url: "https://example.com/i.png".into(),
                }),
                ToolResultContent::ImageRef(ToolImageRef {
                    sha256: "a".repeat(64),
                    media_type: "image/png".into(),
                    width: 4,
                    height: 4,
                    byte_size: 40,
                }),
            ],
            true,
        );
        assert_eq!(
            rendered,
            "[tool_error]\nok\n[image omitted: image/webp]\n[image omitted: url]\n[image omitted: image/png (4x4)]"
        );
    }

    #[test]
    fn resolves_openai_cache_retention_across_model_families_and_policies() {
        use super::{
            OpenAiCacheRetentionDirective as Dir, OpenAiWirePromptCacheOptions,
            openai_retention_wire_fields, resolve_openai_cache_retention,
        };
        use agent_core::PromptCachePolicy;

        let default_pol = PromptCachePolicy::enabled_default();
        let extended_pol = PromptCachePolicy::enabled_extended();

        // 1. 免费 24h 模型族（gpt-4.1* / gpt-5 / gpt-5.1..5.5）在 Default 与 Extended 下均自动启用 24h
        for model in [
            "gpt-4.1",
            "gpt-4.1-mini",
            "openai/GPT-5",
            "gpt-5-codex",
            "gpt-5.1",
            "gpt-5.2-pro",
            "gpt-5.3-codex",
            "gpt-5.4-nano",
            "gpt-5.5-pro",
        ] {
            assert_eq!(
                resolve_openai_cache_retention(model, default_pol, true),
                Dir::Retention24h,
                "model={model} default"
            );
            assert_eq!(
                resolve_openai_cache_retention(model, extended_pol, true),
                Dir::Retention24h,
                "model={model} extended"
            );
            assert_eq!(
                resolve_openai_cache_retention(model, PromptCachePolicy::Disabled, true),
                Dir::None,
                "model={model} disabled"
            );
            assert_eq!(
                resolve_openai_cache_retention(model, default_pol, false),
                Dir::None,
                "model={model} unsupported endpoint"
            );
        }

        // 2. 新一代付费长保留模型族（gpt-5.6+ / gpt-6*）：仅 Extended 发 12h，Default 走官方 30m 默认
        for model in [
            "gpt-5.6",
            "gpt-5.6-luna",
            "gpt-5.10-pro",
            "gpt-6",
            "gpt-6-astra",
            "gpt-6.1-sol",
            "gpt-6.3-astra-healthcare",
            "openai/gpt-6.2-sol:latest",
        ] {
            assert_eq!(
                resolve_openai_cache_retention(model, default_pol, true),
                Dir::None,
                "model={model} default should omit paid ttl"
            );
            assert_eq!(
                resolve_openai_cache_retention(model, extended_pol, true),
                Dir::OptionsTtl12h,
                "model={model} extended should use 12h options"
            );
            assert_eq!(
                resolve_openai_cache_retention(model, PromptCachePolicy::Disabled, true),
                Dir::None,
                "model={model} disabled"
            );
        }

        // 3. 不支持扩展保留的模型（gpt-4o / o3 / o4-mini / 未知模型）绝不发送保留参数以防 HTTP 400
        for model in [
            "gpt-4o",
            "gpt-4o-mini",
            "gpt-4o-2024-11-20",
            "gpt-4-turbo",
            "o1",
            "o3-mini",
            "o4-mini-2025-04-16",
            "gpt-daybreak-blue-latest",
            "deepseek-chat",
            "custom-model",
        ] {
            assert_eq!(
                resolve_openai_cache_retention(model, default_pol, true),
                Dir::None,
                "model={model} default"
            );
            assert_eq!(
                resolve_openai_cache_retention(model, extended_pol, true),
                Dir::None,
                "model={model} extended"
            );
        }

        assert_eq!(openai_retention_wire_fields(Dir::None), (None, None));
        assert_eq!(
            openai_retention_wire_fields(Dir::Retention24h),
            (Some("24h"), None)
        );
        assert_eq!(
            openai_retention_wire_fields(Dir::OptionsTtl12h),
            (None, Some(OpenAiWirePromptCacheOptions { ttl: "12h" }))
        );
    }
}
