//! `provider-common` 上下文超窗错误归一化与防误报矩阵测试。

use agent_core::{CoreError, ProviderRecoveryAction, SecretString};
use provider_common::{
    CONTEXT_LENGTH_EXCEEDED_CODE, is_context_window_exceeded_error, map_http_error,
};

#[test]
fn normalizes_http_context_overflow_across_statuses_and_formats() {
    let secret = SecretString::new("gw-overflow-secret-88");
    let overflow_cases: &[(u16, &[u8])] = &[
        (
            400,
            br#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 213462 tokens > 200000 maximum"}}"#,
        ),
        (
            400,
            br#"{"error":{"message":"This model's maximum context length is 128000 tokens.","type":"invalid_request_error","code":"context_length_exceeded"}}"#,
        ),
        (
            400,
            br#"{"error":{"message":"Your input exceeds the context window of this model. gw-overflow-secret-88","type":"invalid_request_error","code":null}}"#,
        ),
        (
            400,
            br#"{"error":{"message":"This model's maximum context length is 65536 tokens.","type":"invalid_request_error","code":"invalid_request_error"}}"#,
        ),
        (
            400,
            br#"{"error":{"type":"ValidationException","message":"Input is too long for requested model."}}"#,
        ),
        (
            400,
            br#"{"error":{"code":400,"message":"The input token count (1200000) exceeds the maximum number of tokens allowed (1048576)."}}"#,
        ),
        (
            400,
            br#"{"error":{"message":"Invalid request: Your request exceeded model token limit: 131072"}}"#,
        ),
        (
            413,
            br#"{"type":"error","error":{"type":"request_too_large","message":"prompt is too long: 205000 tokens > 200000 maximum"}}"#,
        ),
        (413, b"prompt is too long: 210000 > 200000"),
        (
            422,
            br#"{"error":{"message":"Input validation error: `inputs` tokens + `max_new_tokens` must be <= 32768."}}"#,
        ),
        (
            422,
            br#"{"detail":"Decoder prompt length (40000) exceeds max_model_len (32768)"}"#,
        ),
        (
            400,
            "{\"error\":{\"message\":\"请求超出最大上下文窗口限制\"}}".as_bytes(),
        ),
        (
            500,
            br#"{"error":{"type":"server_error","code":"context_length_exceeded","message":"proxy wrapped overflow"}}"#,
        ),
    ];

    for (status, body) in overflow_cases {
        let err = map_http_error(*status, body, Some(&secret));
        match err {
            CoreError::Provider {
                code,
                message,
                recovery,
                status_code,
                ..
            } => {
                assert_eq!(
                    code.as_deref(),
                    Some(CONTEXT_LENGTH_EXCEEDED_CODE),
                    "status={status} body={}",
                    String::from_utf8_lossy(body)
                );
                assert_eq!(
                    recovery,
                    ProviderRecoveryAction::ContextOverflow,
                    "超窗错误必须置 ContextOverflow"
                );
                assert_eq!(status_code, Some(*status));
                assert!(!message.contains("gw-overflow-secret-88"));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }
    }
}

#[test]
fn rejects_rate_limit_output_param_and_auth_false_positives() {
    let negative_cases: &[(u16, &[u8], Option<&str>, ProviderRecoveryAction)] = &[
        (
            413,
            br#"{"error":{"message":"Request too large for model llama-3 on tokens per minute (TPM): Limit 6000, Requested 7000","type":"tokens","code":"rate_limit_exceeded"}}"#,
            Some("rate_limit_exceeded"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            413,
            br#"{"type":"error","error":{"type":"request_too_large","message":"Request exceeds the maximum size"}}"#,
            Some("request_too_large"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            429,
            br#"{"error":{"message":"Rate limit reached on tokens per min (TPM): Limit 30000, Requested 35000","code":"rate_limit_exceeded"}}"#,
            Some("rate_limit_exceeded"),
            ProviderRecoveryAction::RateLimitedOrOverloaded,
        ),
        (
            429,
            br#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#,
            Some("insufficient_quota"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            400,
            br#"{"error":{"message":"Invalid 'max_tokens': 100000. This model supports at most 16384 completion tokens.","type":"invalid_request_error"}}"#,
            Some("invalid_request_error"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            400,
            br#"{"error":{"message":"max_output_tokens (50000) exceeds the maximum number of tokens allowed (16384)","type":"invalid_request_error"}}"#,
            Some("invalid_request_error"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            400,
            br#"{"error":{"message":"Invalid 'tools[0].function.name': string too long","code":"string_above_max_length"}}"#,
            Some("string_above_max_length"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            400,
            br#"{"error":{"message":"Input length must not exceed 64 characters","type":"invalid_request_error"}}"#,
            Some("invalid_request_error"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            400,
            br#"{"error":{"message":"Monthly token limit exceeded for organization","type":"billing_error"}}"#,
            Some("billing_error"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            401,
            br#"{"error":{"type":"authentication_error","message":"context_length_exceeded spoof"}}"#,
            Some("authentication_error"),
            ProviderRecoveryAction::Fatal,
        ),
        (
            529,
            br#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            Some("overloaded_error"),
            ProviderRecoveryAction::RateLimitedOrOverloaded,
        ),
        (413, b"", None, ProviderRecoveryAction::Fatal),
    ];

    for (status, body, expected_code, expected_recovery) in negative_cases {
        let err = map_http_error(*status, body, None);
        match err {
            CoreError::Provider {
                code,
                recovery,
                status_code,
                ..
            } => {
                assert_ne!(
                    code.as_deref(),
                    Some(CONTEXT_LENGTH_EXCEEDED_CODE),
                    "负样本不得误判为超窗：status={status} body={}",
                    String::from_utf8_lossy(body)
                );
                assert_eq!(code.as_deref(), *expected_code);
                assert_eq!(recovery, *expected_recovery);
                assert_eq!(status_code, Some(*status));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }
    }

    assert!(!is_context_window_exceeded_error(
        Some(403),
        Some("context_length_exceeded"),
        None,
        "context window exceeded"
    ));
}
