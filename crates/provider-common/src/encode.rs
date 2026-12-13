//! 三协议模型适配器共享的请求基础校验与出站内容块编码辅助。

use agent_core::{CoreError, ImageSource, ModelRequest, ToolImageRef, ToolResultContent};
use serde_json::{Map, Value};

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

/// 禁止未水化的工具图片引用绕过 `ImageHydrationHook` 直接进入任意协议出站负载。
#[must_use]
pub fn unhydrated_tool_image_ref_error(img_ref: &ToolImageRef) -> CoreError {
    let target = match img_ref {
        ToolImageRef::LocalFile { display_path, .. } => format!("local_file:{display_path}"),
        ToolImageRef::Attachment { attachment_id, .. } => {
            format!("attachment:{attachment_id}")
        }
    };
    CoreError::Internal {
        message: format!("未水化的工具图片引用不允许直接发送至模型: {target}"),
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
            ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                display_path,
                media_type,
                ..
            }) => {
                segments.push(format!("[image omitted: {display_path} ({media_type})]"));
            }
            ToolResultContent::ImageRef(ToolImageRef::Attachment {
                media_type,
                source_label,
                ..
            }) => {
                let label = source_label.as_deref().unwrap_or("attachment");
                segments.push(format!("[image omitted: {label} ({media_type})]"));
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
    use agent_core::{CoreError, ImageSource, ModelRequest, ToolImageRef, ToolResultContent};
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
                ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                    path: "/repo/a.png".into(),
                    display_path: "a.png".into(),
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
            "[tool_error]\nok\n[image omitted: image/webp]\n[image omitted: url]\n[image omitted: a.png (image/png)]"
        );
    }
}
