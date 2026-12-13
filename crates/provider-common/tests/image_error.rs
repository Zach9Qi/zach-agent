//! `provider-common` 图片输入拒收错误归一化与防误报测试（T-133）。

use agent_core::{CoreError, SecretString};
use provider_common::{
    CONTEXT_LENGTH_EXCEEDED_CODE, IMAGE_INPUT_REJECTED_CODE, is_image_input_rejected_error,
    map_http_error, parse_sse_error,
};
use serde_json::json;

#[test]
fn normalizes_provider_image_rejected_errors_across_protocols() {
    let secret = SecretString::new("gw-img-secret-99");
    let positive_cases: &[(u16, &[u8])] = &[
        (
            400,
            br#"{"type":"error","error":{"type":"invalid_request_error","message":"messages.0.content.1.image.source.base64.data: image exceeds 5 MB maximum: 6200000 bytes > 5242880 bytes"}}"#,
        ),
        (
            400,
            br#"{"type":"error","error":{"type":"invalid_request_error","message":"At least one of the image dimensions exceed max allowed size for many-image requests: 2000 pixels"}}"#,
        ),
        (
            400,
            br#"{"error":{"message":"Invalid image input. gw-img-secret-99","type":"invalid_request_error","code":"invalid_image_format"}}"#,
        ),
        (
            400,
            br#"{"error":{"message":"Model deepseek-chat does not support image inputs","type":"invalid_request_error"}}"#,
        ),
        (
            400,
            br#"{"error":{"message":"No endpoints found that support image input"}}"#,
        ),
        (
            400,
            br#"{"error":{"message":"Animated GIF is not supported for image_url input"}}"#,
        ),
        (
            422,
            br#"{"error":{"message":"unknown variant `image_url`, expected `text`"}}"#,
        ),
        (
            400,
            "{\"error\":{\"message\":\"当前模型不支持图片输入\"}}".as_bytes(),
        ),
        (
            400,
            br#"{"error":{"message":"Too many images in request (max 20)"}}"#,
        ),
    ];

    for (status, body) in positive_cases {
        let err = map_http_error(*status, body, Some(&secret));
        match err {
            CoreError::Provider {
                code,
                message,
                retryable,
                status_code,
            } => {
                assert_eq!(
                    code.as_deref(),
                    Some(IMAGE_INPUT_REJECTED_CODE),
                    "status={status} body={}",
                    String::from_utf8_lossy(body)
                );
                assert!(!retryable);
                assert_eq!(status_code, Some(*status));
                assert!(!message.contains("gw-img-secret-99"));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }
    }

    // SSE 内嵌错误同样走统一归一化
    let sse_err = parse_sse_error(
        &json!({
            "type": "error",
            "code": "invalid_image_url",
            "message": "Could not process image",
            "status": 400
        }),
        Some("stream_error"),
        "fallback",
        true,
        None,
    );
    assert!(sse_err.is_image_input_rejected());
}

#[test]
fn rejects_non_image_errors_and_preserves_overflow_priority() {
    // 1) 上下文超窗即使消息包含 image 也不得被抢占
    let overflow = map_http_error(
        400,
        br#"{"error":{"code":"context_length_exceeded","message":"prompt is too long after image tokens"}}"#,
        None,
    );
    assert!(matches!(
        overflow,
        CoreError::Provider { code: Some(ref c), .. } if c == CONTEXT_LENGTH_EXCEEDED_CODE
    ));
    assert!(!overflow.is_image_input_rejected());

    // 2) 非 400/413/422 状态码、限流、鉴权、通用 413、普通参数错误均不得命中
    let negative_cases = [
        (
            Some(401),
            Some("authentication_error"),
            None,
            "invalid image key",
        ),
        (
            Some(429),
            Some("rate_limit_exceeded"),
            None,
            "image rate limit",
        ),
        (Some(500), Some("invalid_image"), None, "server error"),
        (
            Some(400),
            Some("invalid_request_error"),
            None,
            "invalid tool schema",
        ),
        (
            Some(413),
            Some("request_too_large"),
            None,
            "Request exceeds the maximum size",
        ),
        (
            Some(400),
            Some("invalid_request_error"),
            None,
            "max_output_tokens exceeds maximum allowed for vision model",
        ),
    ];
    for (status, code, kind, msg) in negative_cases {
        assert!(
            !is_image_input_rejected_error(status, code, kind, msg),
            "负样本不得误判为图片拒收：status={status:?} code={code:?} msg={msg}"
        );
    }
}
