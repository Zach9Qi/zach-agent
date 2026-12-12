use agent_core::{CoreError, SecretString};
use agent_runtime::{
    AttachmentDataDto, AttachmentDataStatusDto, AuthModeDto, CancelRunAck, CancelRunInput,
    ChatStreamEnvelope, ChatStreamEvent, CustomConnectionDto, GetAttachmentDataInput,
    ImageAttachmentInput, ImageDropEventDto, IpcError, IpcErrorCode, ModelOverrideDto,
    PickImageFilesInput, PickedImageFileDto, PickedImageFilesDto, PlatformDto, ProtocolKindDto,
    ProviderPresetDto, ProviderPresetIdDto, ProviderProfileDto, ReasoningEffortDto,
    ResolvedModelMetaDto, RunFinishedOutcomeDto, RuntimeStatusDto, SaveProviderProfileInput,
    SaveSecurityPolicyInput, SendMessageInput, SessionAttachmentDto,
    SetAttachmentRetentionDaysInput, StartRunAck, StopReasonDto, SyncProviderModelsInput,
    TokenUsageDto, list_provider_preset_dtos, to_ipc_error,
};
use serde_json::{Value, json};

use super::support::{assert_no_json_null, sorted_keys};

fn stream_env(seq: u64, event: ChatStreamEvent) -> ChatStreamEnvelope {
    ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq,
        event,
    }
}

#[test]
fn runtime_status_dto_serializes_with_exact_camel_case_keys_and_no_secret_fields() {
    let dto = RuntimeStatusDto {
        platform: PlatformDto::current(),
        active_profile_id: Some("anthropic".to_owned()),
        active_model: Some("claude-sonnet-4-5".to_owned()),
        reasoning_effort: None,
        supported_reasoning_efforts: vec![
            ReasoningEffortDto::Low,
            ReasoningEffortDto::Medium,
            ReasoningEffortDto::High,
            ReasoningEffortDto::XHigh,
            ReasoningEffortDto::Max,
        ],
        profiles: vec![ProviderProfileDto {
            id: "anthropic".to_owned(),
            name: "Anthropic".to_owned(),
            preset: ProviderPresetIdDto::Anthropic,
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: provider_anthropic::DEFAULT_BASE_URL.to_owned(),
            custom: None,
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["claude-sonnet-4-5".to_owned()],
            supports_model_listing: true,
            api_key_configured: false,
            model_overrides: Default::default(),
            resolved_models: Default::default(),
        }],
        provider_presets: list_provider_preset_dtos(),
        favorite_models: Vec::new(),
        recent_models: Vec::new(),
        max_steps: None,
        auto_compact_enabled: true,
        auto_compact_threshold_percent: 85,
        attachment_retention_days: 30,
    };
    let val = serde_json::to_value(&dto).unwrap();
    assert_eq!(
        sorted_keys(&val),
        [
            "activeModel",
            "activeProfileId",
            "attachmentRetentionDays",
            "autoCompactEnabled",
            "autoCompactThresholdPercent",
            "favoriteModels",
            "maxSteps",
            "platform",
            "profiles",
            "providerPresets",
            "reasoningEffort",
            "recentModels",
            "supportedReasoningEfforts",
        ]
    );
    assert_eq!(val["activeProfileId"], "anthropic");
    assert_eq!(val["activeModel"], "claude-sonnet-4-5");
    assert_eq!(val["reasoningEffort"], Value::Null);
    assert_eq!(
        val["supportedReasoningEfforts"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
    assert_eq!(val["maxSteps"], Value::Null);
    assert!(matches!(
        val["platform"].as_str(),
        Some("macos" | "windows" | "linux")
    ));
    let profile_val = &val["profiles"][0];
    assert_eq!(
        sorted_keys(profile_val),
        [
            "apiKeyConfigured",
            "baseUrl",
            "customModels",
            "id",
            "maxOutputTokens",
            "modelOverrides",
            "name",
            "preset",
            "protocol",
            "resolvedModels",
            "supportsModelListing",
            "syncedModels",
        ]
    );
    assert_eq!(profile_val["preset"], "anthropic");
    assert_eq!(profile_val["protocol"], "anthropic_messages");
    assert_eq!(profile_val["maxOutputTokens"], Value::Null);
    assert_eq!(profile_val["supportsModelListing"], true);
    assert_eq!(profile_val["apiKeyConfigured"], false);

    let presets = val["providerPresets"].as_array().expect("应为预设数组");
    assert_eq!(presets.len(), 7);
    assert_eq!(
        sorted_keys(&presets[0]),
        [
            "baseUrl",
            "defaultModels",
            "id",
            "name",
            "protocol",
            "supportsModelListing",
        ]
    );

    let bearer_val = serde_json::to_value(AuthModeDto::Bearer).unwrap();
    assert_eq!(bearer_val, "bearer");
    assert_eq!(serde_json::to_value(PlatformDto::Macos).unwrap(), "macos");
    assert_eq!(
        serde_json::to_value(PlatformDto::Windows).unwrap(),
        "windows"
    );
    assert_eq!(serde_json::to_value(PlatformDto::Linux).unwrap(), "linux");
}

#[test]
fn save_provider_profile_input_enforces_camel_case_deny_unknown_fields_and_redacted_debug() {
    let parsed: SaveProviderProfileInput = serde_json::from_value(json!({
        "id": "ant-relay",
        "name": "Anthropic 中转",
        "preset": "custom",
        "custom": {
            "protocol": "anthropic_messages",
            "baseUrl": "https://relay.example.com",
            "authMode": "bearer"
        },
        "maxOutputTokens": 4096,
        "syncedModels": ["claude-sonnet-4-5"],
        "customModels": ["claude-opus-4-1"],
        "apiKey": "sk-ant-secret-debug-check-999",
        "clearApiKey": false,
        "activate": true,
        "preferredModel": "claude-sonnet-4-5"
    }))
    .expect("合法 SaveProviderProfileInput 应反序列化成功");
    assert_eq!(parsed.id, "ant-relay");
    assert_eq!(parsed.preset, ProviderPresetIdDto::Custom);
    assert_eq!(
        parsed.custom,
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://relay.example.com".into(),
            auth_mode: Some(AuthModeDto::Bearer),
            include_usage: None,
        })
    );
    assert_eq!(parsed.max_output_tokens, Some(4096));
    assert!(!parsed.clear_api_key);
    assert_eq!(
        parsed.api_key.as_ref().map(SecretString::expose),
        Some("sk-ant-secret-debug-check-999")
    );

    let debug = format!("{parsed:?}");
    assert!(
        !debug.contains("sk-ant-secret-debug-check-999"),
        "Debug 不得泄露明文密钥：{debug}"
    );
    assert!(
        debug.contains("[REDACTED]"),
        "Debug 应输出 [REDACTED]：{debug}"
    );

    // 省略可选字段与 null apiKey 均合法
    let omitted: SaveProviderProfileInput = serde_json::from_value(json!({
        "id": "p1",
        "name": "P1",
        "preset": "openai"
    }))
    .unwrap();
    assert!(omitted.api_key.is_none());
    assert!(!omitted.clear_api_key);
    assert!(omitted.custom.is_none());

    let null_key: SaveProviderProfileInput = serde_json::from_value(json!({
        "id": "p1",
        "name": "P1",
        "preset": "anthropic",
        "apiKey": null
    }))
    .unwrap();
    assert!(null_key.api_key.is_none());

    // 已删除旧字段与未知字段必须被 deny_unknown_fields 拒绝
    for rejected_save in [
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "extraField": true }),
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "protocol": "anthropic_messages" }),
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "baseUrl": "https://api.anthropic.com" }),
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "anthropic": { "authMode": "api_key" } }),
        json!({ "id": "p1", "name": "P1", "preset": "deepseek", "openaiChat": { "includeUsage": true } }),
        json!({ "id": "p1", "name": "P1", "preset": "deepseek", "systemRole": "system" }),
        json!({ "id": "p1", "name": "P1", "preset": "deepseek", "maxTokensParam": "max_tokens" }),
        json!({
            "id": "p1",
            "name": "P1",
            "preset": "custom",
            "custom": {
                "protocol": "openai_chat_completions",
                "baseUrl": "https://relay.example.com",
                "systemRole": "system"
            }
        }),
        json!({
            "id": "p1",
            "name": "P1",
            "preset": "custom",
            "custom": {
                "protocol": "openai_chat_completions",
                "baseUrl": "https://relay.example.com",
                "maxTokensParam": "max_tokens"
            }
        }),
    ] {
        assert!(
            serde_json::from_value::<SaveProviderProfileInput>(rejected_save.clone()).is_err(),
            "SaveProviderProfileInput 必须拒绝已删除/未知字段：{rejected_save}"
        );
    }
}

#[test]
fn sync_preset_profile_and_policy_inputs_reject_unknown_and_removed_fields() {
    let sync_input: SyncProviderModelsInput = serde_json::from_value(json!({
        "preset": "custom",
        "custom": {
            "protocol": "openai_chat_completions",
            "baseUrl": "https://relay.example.com"
        },
        "apiKey": "sk-sync-secret-check-888"
    }))
    .unwrap();
    let sync_debug = format!("{sync_input:?}");
    assert!(!sync_debug.contains("sk-sync-secret-check-888"));
    assert!(sync_debug.contains("[REDACTED]"));

    for rejected_sync in [
        json!({ "preset": "anthropic", "unknown": 1 }),
        json!({ "preset": "anthropic", "protocol": "anthropic_messages" }),
        json!({ "preset": "anthropic", "baseUrl": "https://api.anthropic.com" }),
        json!({ "preset": "anthropic", "anthropic": { "authMode": "api_key" } }),
        json!({ "preset": "deepseek", "openaiChat": { "includeUsage": true } }),
        json!({ "preset": "deepseek", "systemRole": "system" }),
        json!({ "preset": "deepseek", "maxTokensParam": "max_tokens" }),
    ] {
        assert!(
            serde_json::from_value::<SyncProviderModelsInput>(rejected_sync.clone()).is_err(),
            "SyncProviderModelsInput 必须拒绝已删除/未知字段：{rejected_sync}"
        );
    }

    // ProviderPresetDto 与 ProviderProfileDto 同样拒绝未知与已删除字段
    assert!(
        serde_json::from_value::<ProviderPresetDto>(json!({
            "id": "anthropic",
            "name": "Anthropic",
            "protocol": "anthropic_messages",
            "baseUrl": "https://api.anthropic.com",
            "supportsModelListing": true,
            "defaultModels": [],
            "extra": 1
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<ProviderProfileDto>(json!({
            "id": "ant-main",
            "name": "Anthropic",
            "preset": "anthropic",
            "protocol": "anthropic_messages",
            "baseUrl": "https://api.anthropic.com",
            "anthropic": { "authMode": "api_key" },
            "maxOutputTokens": null,
            "syncedModels": [],
            "customModels": [],
            "supportsModelListing": true,
            "apiKeyConfigured": false
        }))
        .is_err()
    );

    assert!(
        serde_json::from_value::<SaveSecurityPolicyInput>(json!({
            "defaultMode": "auto_edit",
            "protectedPaths": [],
            "workspaceTrust": {}
        }))
        .is_err(),
        "SaveSecurityPolicyInput 必须拒绝通过保存策略直接注入 workspaceTrust"
    );
    assert!(
        serde_json::from_value::<SaveSecurityPolicyInput>(json!({
            "builtinDefaults": {},
            "customRules": [],
            "deniedPathPatterns": [],
            "enableHighRiskCommandBaseline": false
        }))
        .is_err(),
        "SaveSecurityPolicyInput 必须在反序列化期拒绝旧字段及任何未知字段"
    );
}

#[test]
fn send_message_and_cancel_run_inputs_enforce_camel_case_and_deny_unknown_fields() {
    let send_new: SendMessageInput = serde_json::from_value(json!({
        "content": "你好"
    }))
    .unwrap();
    assert_eq!(send_new.session_id, None);
    assert_eq!(send_new.content, "你好");

    let send_null: SendMessageInput = serde_json::from_value(json!({
        "sessionId": null,
        "content": "你好"
    }))
    .unwrap();
    assert_eq!(send_null.session_id, None);

    let send_existing: SendMessageInput = serde_json::from_value(json!({
        "sessionId": "sess-1",
        "content": "继续"
    }))
    .unwrap();
    assert_eq!(send_existing.session_id.as_deref(), Some("sess-1"));

    assert!(
        serde_json::from_value::<SendMessageInput>(json!({
            "content": "你好",
            "session_id": "wrong-case"
        }))
        .is_err(),
        "SendMessageInput 必须拒绝 snake_case 或未知字段"
    );

    let cancel_min: CancelRunInput = serde_json::from_value(json!({
        "sessionId": "sess-1"
    }))
    .unwrap();
    assert_eq!(cancel_min.session_id, "sess-1");
    assert_eq!(cancel_min.run_id, None);

    let cancel_full: CancelRunInput = serde_json::from_value(json!({
        "sessionId": "sess-1",
        "runId": "run-2"
    }))
    .unwrap();
    assert_eq!(cancel_full.run_id.as_deref(), Some("run-2"));

    assert!(
        serde_json::from_value::<CancelRunInput>(json!({
            "sessionId": "sess-1",
            "unexpected": 1
        }))
        .is_err(),
        "CancelRunInput 必须拒绝未知字段"
    );

    let start_ack = serde_json::to_value(StartRunAck {
        session_id: "sess-1".into(),
        run_id: "run-1".into(),
        workspace_root: None,
        approval_mode: Default::default(),
        attachments: Vec::new(),
    })
    .unwrap();
    assert_eq!(
        sorted_keys(&start_ack),
        ["approvalMode", "runId", "sessionId"]
    );

    let start_ack_ws = serde_json::to_value(StartRunAck {
        session_id: "sess-1".into(),
        run_id: "run-1".into(),
        workspace_root: Some("/repo/app".into()),
        approval_mode: Default::default(),
        attachments: vec![SessionAttachmentDto {
            id: "att-1".into(),
            seq_no: 1,
            message_seq: 0,
            filename: "diagram.png".into(),
            media_type: "image/png".into(),
            byte_size: 512,
            width: 320,
            height: 200,
            created_at_ms: 1_733_100_010_000,
            expired_at_ms: None,
        }],
    })
    .unwrap();
    assert_no_json_null(&start_ack_ws, "StartRunAckWithAttachments");
    assert_eq!(
        sorted_keys(&start_ack_ws),
        [
            "approvalMode",
            "attachments",
            "runId",
            "sessionId",
            "workspaceRoot"
        ]
    );

    let send_with_ws: SendMessageInput = serde_json::from_value(json!({
        "sessionId": null,
        "content": "读取代码",
        "workspaceRoot": "/repo/app",
        "approvalMode": "full_auto"
    }))
    .unwrap();
    assert_eq!(send_with_ws.workspace_root.as_deref(), Some("/repo/app"));
    assert_eq!(
        send_with_ws.approval_mode,
        Some(agent_runtime::ApprovalMode::FullAuto)
    );

    let cancel_ack = serde_json::to_value(CancelRunAck { accepted: true }).unwrap();
    assert_eq!(sorted_keys(&cancel_ack), ["accepted"]);
}

#[test]
fn token_usage_and_ipc_error_codes_match_contract() {
    let min_usage = serde_json::to_value(TokenUsageDto {
        input_tokens: 10,
        output_tokens: 20,
        ..TokenUsageDto::default()
    })
    .unwrap();
    assert_eq!(sorted_keys(&min_usage), ["inputTokens", "outputTokens"]);

    let full_usage = serde_json::to_value(TokenUsageDto {
        input_tokens: 10,
        output_tokens: 20,
        cache_read_tokens: Some(3),
        cache_creation_tokens: Some(4),
        reasoning_tokens: Some(5),
        total_tokens: Some(30),
    })
    .unwrap();
    assert_eq!(
        sorted_keys(&full_usage),
        [
            "cacheCreationTokens",
            "cacheReadTokens",
            "inputTokens",
            "outputTokens",
            "reasoningTokens",
            "totalTokens",
        ]
    );

    let expected_codes = [
        (IpcErrorCode::InvalidInput, "INVALID_INPUT"),
        (IpcErrorCode::InvalidWorkspace, "INVALID_WORKSPACE"),
        (IpcErrorCode::MissingApiKey, "MISSING_API_KEY"),
        (IpcErrorCode::CredentialError, "CREDENTIAL_ERROR"),
        (IpcErrorCode::RunAlreadyActive, "RUN_ALREADY_ACTIVE"),
        (IpcErrorCode::ProviderError, "PROVIDER_ERROR"),
        (IpcErrorCode::StorageError, "STORAGE_ERROR"),
        (IpcErrorCode::InternalError, "INTERNAL_ERROR"),
    ];
    for (variant, expected) in expected_codes {
        assert_eq!(serde_json::to_value(variant).unwrap(), json!(expected));
        let err = IpcError {
            code: variant,
            message: "测试消息".into(),
            retryable: false,
        };
        let v = serde_json::to_value(&err).unwrap();
        assert_eq!(sorted_keys(&v), ["code", "message", "retryable"]);
        assert_eq!(v["code"], expected);
    }
}

#[test]
fn chat_stream_envelope_serializes_lifecycle_and_step_variants_with_snake_tags_and_camel_fields() {
    let sample_usage = TokenUsageDto {
        input_tokens: 12,
        output_tokens: 34,
        ..TokenUsageDto::default()
    };
    let cases = vec![
        (
            stream_env(0, ChatStreamEvent::RunStarted),
            json!({ "sessionId": "s1", "runId": "r1", "seq": 0, "type": "run_started" }),
        ),
        (
            stream_env(
                1,
                ChatStreamEvent::UserMessageCommitted {
                    message_id: "s1:msg:0".into(),
                    turn_seq: 0,
                    created_at_ms: 1_733_100_010_000,
                },
            ),
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 1,
                "type": "user_message_committed",
                "messageId": "s1:msg:0",
                "turnSeq": 0,
                "createdAtMs": 1_733_100_010_000_i64
            }),
        ),
        (
            stream_env(
                1,
                ChatStreamEvent::StepStarted {
                    step_index: 0,
                    model: Some("claude-sonnet-4-5".into()),
                },
            ),
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 1,
                "type": "step_started",
                "stepIndex": 0,
                "model": "claude-sonnet-4-5"
            }),
        ),
        (
            stream_env(
                2,
                ChatStreamEvent::ModelFinished {
                    step_index: 0,
                    model: Some("claude-sonnet-4-5-20250929".into()),
                    first_token_ms: Some(180),
                    model_duration_ms: 950,
                    usage: sample_usage,
                    stop_reason: Some(StopReasonDto::EndTurn),
                    cost_micro_usd: None,
                },
            ),
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 2,
                "type": "model_finished",
                "stepIndex": 0,
                "model": "claude-sonnet-4-5-20250929",
                "firstTokenMs": 180,
                "modelDurationMs": 950,
                "usage": { "inputTokens": 12, "outputTokens": 34 },
                "stopReason": { "kind": "end_turn" }
            }),
        ),
        (
            stream_env(
                4,
                ChatStreamEvent::StepFinished {
                    step_index: 0,
                    duration_ms: 1234,
                    first_token_ms: Some(180),
                    model_duration_ms: Some(950),
                    usage: sample_usage,
                    stop_reason: Some(StopReasonDto::EndTurn),
                    model: Some("claude-sonnet-4-5".into()),
                    cost_micro_usd: None,
                },
            ),
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 4,
                "type": "step_finished",
                "stepIndex": 0,
                "durationMs": 1234,
                "firstTokenMs": 180,
                "modelDurationMs": 950,
                "usage": { "inputTokens": 12, "outputTokens": 34 },
                "stopReason": { "kind": "end_turn" },
                "model": "claude-sonnet-4-5"
            }),
        ),
    ];

    for (envelope, expected) in cases {
        assert_eq!(serde_json::to_value(&envelope).unwrap(), expected);
    }
}

#[test]
fn chat_stream_envelope_serializes_delta_and_run_finished_variants_and_outcomes() {
    let cases = vec![
        (
            stream_env(
                2,
                ChatStreamEvent::ThinkingDelta {
                    step_index: 0,
                    block_index: 0,
                    delta: "思考中".into(),
                },
            ),
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 2,
                "type": "thinking_delta",
                "stepIndex": 0,
                "blockIndex": 0,
                "delta": "思考中"
            }),
        ),
        (
            stream_env(
                3,
                ChatStreamEvent::TextDelta {
                    step_index: 0,
                    block_index: 1,
                    delta: "你好".into(),
                },
            ),
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 3,
                "type": "text_delta",
                "stepIndex": 0,
                "blockIndex": 1,
                "delta": "你好"
            }),
        ),
        (
            stream_env(
                5,
                ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Completed,
                    usage: TokenUsageDto {
                        input_tokens: 12,
                        output_tokens: 34,
                        ..TokenUsageDto::default()
                    },
                    finished_at_ms: 1_733_100_030_000,
                    error: None,
                },
            ),
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 5,
                "type": "run_finished",
                "outcome": "completed",
                "usage": { "inputTokens": 12, "outputTokens": 34 },
                "finishedAtMs": 1_733_100_030_000_i64
            }),
        ),
        (
            stream_env(
                6,
                ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Failed,
                    usage: TokenUsageDto::default(),
                    finished_at_ms: 1_733_100_040_000,
                    error: Some(IpcError {
                        code: IpcErrorCode::ProviderError,
                        message: "网关拒绝".into(),
                        retryable: true,
                    }),
                },
            ),
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 6,
                "type": "run_finished",
                "outcome": "failed",
                "usage": { "inputTokens": 0, "outputTokens": 0 },
                "finishedAtMs": 1_733_100_040_000_i64,
                "error": {
                    "code": "PROVIDER_ERROR",
                    "message": "网关拒绝",
                    "retryable": true
                }
            }),
        ),
    ];

    for (envelope, expected) in cases {
        assert_eq!(serde_json::to_value(&envelope).unwrap(), expected);
    }

    assert_eq!(
        serde_json::to_value(RunFinishedOutcomeDto::Cancelled).unwrap(),
        "cancelled"
    );
    assert_eq!(
        serde_json::to_value(RunFinishedOutcomeDto::MaxStepsExceeded).unwrap(),
        "max_steps_exceeded"
    );
}

#[test]
fn to_ipc_error_maps_core_errors_and_redacts_all_secret_patterns() {
    let provider_err = CoreError::Provider {
        code: Some("authentication_error".into()),
        message: concat!(
            "认证失败 sk-ant-api03-secret-99999 ",
            "Bearer gw_bearer_token_123 ",
            "Bearer \"quoted_bearer_124\" ",
            "x-api-key: raw_key_42 ",
            "x-api-key=eq_key_55 ",
            "{\"x-api-key\": \"json_key_66\", \"x-api-key\" : \"spaced_json_key_67\", ",
            "\"authorization\": \"Bearer json_auth_77\", \"authorization\" : \"Basic spaced_auth_78\"} ",
            "Authorization: raw_auth_88 ",
            "Authorization: Bearer \"quoted_auth_bearer_89\" ",
            "Authorization: Basic 'quoted_basic_90'"
        )
        .into(),
        retryable: true,
        status_code: Some(401),
    };
    let mapped = to_ipc_error(&provider_err);
    assert_eq!(mapped.code, IpcErrorCode::ProviderError);
    assert!(mapped.retryable);
    for leak in [
        "sk-ant-api03-secret-99999",
        "gw_bearer_token_123",
        "quoted_bearer_124",
        "raw_key_42",
        "eq_key_55",
        "json_key_66",
        "spaced_json_key_67",
        "json_auth_77",
        "spaced_auth_78",
        "raw_auth_88",
        "quoted_auth_bearer_89",
        "quoted_basic_90",
    ] {
        assert!(
            !mapped.message.contains(leak),
            "错误消息未擦除敏感片段 `{leak}`：{}",
            mapped.message
        );
    }
    assert!(mapped.message.contains("[REDACTED]"));

    assert_eq!(
        to_ipc_error(&CoreError::InvalidInput {
            message: "坏输入".into()
        })
        .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        to_ipc_error(&CoreError::Credential {
            message: "钥匙串失败".into()
        })
        .code,
        IpcErrorCode::CredentialError
    );
    assert_eq!(
        to_ipc_error(&CoreError::Storage {
            message: "存储失败".into()
        })
        .code,
        IpcErrorCode::StorageError
    );
    assert_eq!(
        to_ipc_error(&CoreError::Internal {
            message: "task-123456 内部故障 sk-internal-123456".into()
        }),
        IpcError {
            code: IpcErrorCode::InternalError,
            message: "内核内部错误: task-123456 内部故障 [REDACTED]".into(),
            retryable: false,
        }
    );
}

#[test]
fn model_override_and_resolved_meta_omit_none_supports_vision_with_zero_json_null() {
    let profile = ProviderProfileDto {
        id: "vision-wire".into(),
        name: "Vision Wire".into(),
        preset: ProviderPresetIdDto::Openai,
        protocol: ProtocolKindDto::OpenAiResponses,
        base_url: "https://api.openai.com".into(),
        custom: None,
        max_output_tokens: None,
        synced_models: vec!["gpt-5".into(), "text-only".into(), "unknown".into()],
        custom_models: Vec::new(),
        supports_model_listing: true,
        api_key_configured: true,
        model_overrides: std::collections::BTreeMap::from([
            (
                "text-only".into(),
                ModelOverrideDto {
                    supports_vision: Some(false),
                    ..ModelOverrideDto::default()
                },
            ),
            ("unknown".into(), ModelOverrideDto::default()),
        ]),
        resolved_models: std::collections::BTreeMap::from([
            (
                "gpt-5".into(),
                ResolvedModelMetaDto {
                    display_name: Some("GPT-5".into()),
                    context_window: 400_000,
                    max_output_tokens: None,
                    pricing: None,
                    supports_vision: Some(true),
                },
            ),
            (
                "text-only".into(),
                ResolvedModelMetaDto {
                    display_name: None,
                    context_window: 128_000,
                    max_output_tokens: None,
                    pricing: None,
                    supports_vision: Some(false),
                },
            ),
            (
                "unknown".into(),
                ResolvedModelMetaDto {
                    display_name: None,
                    context_window: 200_000,
                    max_output_tokens: None,
                    pricing: None,
                    supports_vision: None,
                },
            ),
        ]),
    };

    let val = serde_json::to_value(&profile).unwrap();
    assert_no_json_null(&val["modelOverrides"], "profile.modelOverrides");
    assert_no_json_null(&val["resolvedModels"], "profile.resolvedModels");
    assert_eq!(
        val["modelOverrides"]["text-only"],
        json!({ "supportsVision": false })
    );
    assert_eq!(val["modelOverrides"]["unknown"], json!({}));
    assert_eq!(val["resolvedModels"]["gpt-5"]["supportsVision"], true);
    assert_eq!(val["resolvedModels"]["text-only"]["supportsVision"], false);
    assert!(
        val["resolvedModels"]["unknown"]
            .as_object()
            .unwrap()
            .get("supportsVision")
            .is_none(),
        "supports_vision=None 必须省略 supportsVision 键而非输出 null"
    );
}

#[test]
fn multimodal_image_attachment_dtos_match_wire_contract_with_zero_json_null() {
    let send_pure_image: SendMessageInput = serde_json::from_value(json!({
        "sessionId": "s1",
        "content": "",
        "attachments": [{
            "filename": "shot.png",
            "mediaType": "image/png",
            "base64Data": "AAAA"
        }],
        "referencedAttachmentIds": ["att-prev-1"]
    }))
    .unwrap();
    assert_eq!(send_pure_image.content, "");
    assert_eq!(send_pure_image.attachments.len(), 1);
    assert_eq!(
        send_pure_image.referenced_attachment_ids,
        vec!["att-prev-1"]
    );

    let _bad_att_unknown = serde_json::from_value::<ImageAttachmentInput>(json!({
        "filename": "shot.png",
        "mediaType": "image/png",
        "base64Data": "AAAA",
        "extra": 1
    }))
    .expect_err("ImageAttachmentInput 必须拒绝未知字段");

    let _: GetAttachmentDataInput = serde_json::from_value(json!({
        "sessionId": "s1",
        "attachmentId": "att-1"
    }))
    .unwrap();
    let _: PickImageFilesInput = serde_json::from_value(json!({})).unwrap();
    let _: SetAttachmentRetentionDaysInput =
        serde_json::from_value(json!({ "retentionDays": 30 })).unwrap();

    let active = serde_json::to_value(AttachmentDataDto {
        status: AttachmentDataStatusDto::Active,
        data_url: Some("data:image/png;base64,AAAA".into()),
    })
    .unwrap();
    assert_no_json_null(&active, "AttachmentDataDto::Active");
    assert_eq!(sorted_keys(&active), ["dataUrl", "status"]);

    let expired = serde_json::to_value(AttachmentDataDto {
        status: AttachmentDataStatusDto::Expired,
        data_url: None,
    })
    .unwrap();
    assert_no_json_null(&expired, "AttachmentDataDto::Expired");
    assert_eq!(sorted_keys(&expired), ["status"]);

    let picked = serde_json::to_value(PickedImageFilesDto {
        files: vec![PickedImageFileDto {
            filename: "photo.jpg".into(),
            media_type: "image/jpeg".into(),
            width: 100,
            height: 80,
            byte_size: 3,
            base64_data: "AAAA".into(),
        }],
        rejected_count: 1,
        errors: vec!["bad.bmp: 不支持的格式".into()],
    })
    .unwrap();
    assert_no_json_null(&picked, "PickedImageFilesDto");

    for ev in [
        ImageDropEventDto::Enter,
        ImageDropEventDto::Leave,
        ImageDropEventDto::Drop {
            files: Vec::new(),
            rejected_count: 1,
            errors: vec!["foo.svg: 不支持的格式".into()],
        },
    ] {
        let val = serde_json::to_value(&ev).unwrap();
        assert_no_json_null(&val, "ImageDropEventDto");
    }
}
