//! `runtime-dto` 独立契约测试：脱敏投影、部分用量折叠、Shell 偏好解析与 `IpcError` 映射。

use agent_core::{
    AgentEvent, ApprovalPrompt, ApprovalRequest, CompactionDetails, CompactionRecord,
    CompactionTriggerKind, ContentBlock, ContextTelemetry, ContextTokenBreakdown,
    ContextUsageSource, CoreError, ImageSource, ModelResponse, ModelStreamEvent, PartialUsage,
    ProtocolKind, ProviderRecoveryAction, ReasoningOpaque, RememberOption, RememberPayload,
    RetryResolution, SecretString, ShellKind, StopReason, StreamBlockDelta, StreamBlockKind,
    TokenUsage, ToolImageRef, ToolOutput, ToolOutputChannel, ToolResultContent, TraceAttemptRecord,
    TraceAttemptStatus,
};
use runtime_dto::{
    ChatMessageDto, ChatMessageRoleDto, ChatStreamEnvelope, ChatStreamEvent, ContextStatusDto,
    ContextTokenBreakdownDto, CopyImageInput, DefaultModelModeDto, ErrorCategoryDto,
    ImageAttachmentInput, IpcError, IpcErrorCode, ModelOverrideDto, ModelRefDto, PartialUsageDto,
    PickImageFilesInput, PickedImageFileDto, PickedImageFilesDto, PlatformDto, ProviderPresetIdDto,
    ProviderRecoveryActionDto, ReadImageFilesInput, ReasoningEffortDto, ResolvedModelMetaDto,
    ResumeSessionInput, RetryResolutionDto, RevokeTrustTargetDto, RevokeWorkspaceTrustInput,
    RunFinishedOutcomeDto, RuntimeStatusDto, SaveImageAck, SaveImageInput,
    SaveProviderProfileInput, SaveSecurityPolicyInput, SendMessageInput, SessionAttachmentDto,
    SessionCompactionDto, SessionDetailDto, SessionSummaryDto, SetDefaultModelPolicyInput,
    SetDefaultReasoningEffortInput, SetWorkspaceContentTrustInput, SkipRetryWaitAck,
    SkipRetryWaitInput, StartRunAck, StopReasonDto, SyncProviderModelsInput, TerminalShellKindDto,
    TerminalShellPreferenceDto, TerminalWriteInput, TestProviderModelInput, TokenUsageDto,
    ToolOutputDto, ToolResultContentDto, TraceAttemptDto, TraceAttemptStatusDto, TraceStepDto,
    TraceStepStatusDto, WorkspaceContentTrustDto, WorkspaceTrustEntryDto, non_blank_model,
    project_agent_event, project_message_start_usage, project_partial_usage, to_ipc_error,
};
use serde_json::json;

#[test]
fn ipc_error_redacts_secrets_and_maps_core_errors() {
    let err = IpcError::invalid_input("Authorization: Bearer sk-ant-api03-SECRETTOKEN123456");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(!err.message.contains("SECRETTOKEN"));
    assert!(err.message.contains("[REDACTED]"));

    let provider_err = to_ipc_error(&CoreError::Provider {
        message: "upstream failed with sk-proj-SECRETVALUE987654321".into(),
        status_code: Some(429),
        recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
        code: Some("rate_limit".into()),
        retry_after_ms: Some(2_000),
    });
    assert_eq!(provider_err.code, IpcErrorCode::ProviderError);
    assert!(provider_err.retryable);
    assert_eq!(provider_err.category, Some(ErrorCategoryDto::RateLimited));
    assert_eq!(provider_err.retry_after_ms, Some(2_000));
    assert!(!provider_err.message.contains("SECRETVALUE"));

    let fatal_provider_err = to_ipc_error(&CoreError::Provider {
        message: "quota exhausted".into(),
        status_code: Some(429),
        recovery: ProviderRecoveryAction::Fatal,
        code: Some("insufficient_quota".into()),
        retry_after_ms: None,
    });
    assert_eq!(fatal_provider_err.code, IpcErrorCode::ProviderError);
    assert!(!fatal_provider_err.retryable);
    assert_eq!(fatal_provider_err.category, Some(ErrorCategoryDto::Billing));
    assert_eq!(fatal_provider_err.retry_after_ms, None);

    // T-167：重试生命周期流事件正式投影为 ChatStreamEvent，脱敏且零 null。
    let attempt_failed = project_agent_event(&AgentEvent::StepAttemptFailed {
        session_id: "s-1".into(),
        step_index: 0,
        attempt_index: 0,
        model: "gpt-5".into(),
        recovery: ProviderRecoveryAction::TransientTransport,
        error_code: Some("stream_idle_timeout".into()),
        error_message: "idle with sk-ant-api03-RETRYSECRET123456".into(),
        retry_after_ms: None,
        had_partial_output: true,
        duration_ms: 120,
        first_token_ms: Some(40),
    })
    .expect("StepAttemptFailed 必须投影");
    assert!(matches!(
        attempt_failed,
        ChatStreamEvent::StepAttemptFailed {
            recovery: ProviderRecoveryActionDto::TransientTransport,
            ..
        }
    ));
    let attempt_json = serde_json::to_value(&attempt_failed).unwrap();
    assert_eq!(attempt_json["type"], "step_attempt_failed");
    assert_eq!(attempt_json["stepIndex"], 0);
    assert_eq!(attempt_json["attemptIndex"], 0);
    assert_eq!(attempt_json["recovery"], "transient_transport");
    assert_eq!(attempt_json["errorCode"], "stream_idle_timeout");
    assert_eq!(attempt_json["hadPartialOutput"], true);
    assert_eq!(attempt_json["durationMs"], 120);
    assert_eq!(attempt_json["firstTokenMs"], 40);
    assert!(attempt_json.get("retryAfterMs").is_none());
    assert!(!attempt_json.to_string().contains("RETRYSECRET123456"));
    assert!(!contains_json_null(&attempt_json));

    let retry_scheduled = project_agent_event(&AgentEvent::StepRetryScheduled {
        session_id: "s-1".into(),
        step_index: 0,
        attempt_index: 1,
        max_attempts: 5,
        delay_ms: 1_000,
        reason: "rate_limit Bearer tok_sched_secret_99".into(),
        recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
        reset_draft: true,
    })
    .expect("StepRetryScheduled 必须投影");
    let sched_json = serde_json::to_value(&retry_scheduled).unwrap();
    assert_eq!(sched_json["type"], "step_retry_scheduled");
    assert_eq!(sched_json["attemptIndex"], 1);
    assert_eq!(sched_json["maxAttempts"], 5);
    assert_eq!(sched_json["delayMs"], 1_000);
    assert_eq!(sched_json["recovery"], "rate_limited_or_overloaded");
    assert_eq!(sched_json["resetDraft"], true);
    assert!(!sched_json.to_string().contains("tok_sched_secret_99"));
    assert!(!contains_json_null(&sched_json));

    let retry_resolved = project_agent_event(&AgentEvent::StepRetryResolved {
        session_id: "s-1".into(),
        step_index: 0,
        attempt_index: 1,
        resolution: RetryResolution::SkippedWait,
    })
    .expect("StepRetryResolved 必须投影");
    assert!(matches!(
        retry_resolved,
        ChatStreamEvent::StepRetryResolved {
            resolution: RetryResolutionDto::SkippedWait,
            ..
        }
    ));
    assert_eq!(
        serde_json::to_value(&retry_resolved).unwrap(),
        json!({
            "type": "step_retry_resolved",
            "stepIndex": 0,
            "attemptIndex": 1,
            "resolution": "skipped_wait"
        })
    );

    let write_input = TerminalWriteInput {
        terminal_id: "term_1".into(),
        data: "super-secret-password\n".into(),
    };
    let debug = format!("{write_input:?}");
    assert!(!debug.contains("super-secret-password"));
    assert!(debug.contains("[REDACTED]"));
}

#[test]
fn non_blank_model_and_partial_usage_projections_fold_empty_values() {
    assert_eq!(non_blank_model(None), None);
    assert_eq!(non_blank_model(Some("   ")), None);
    assert_eq!(non_blank_model(Some("gpt-5")).as_deref(), Some("gpt-5"));

    // MessageStart 显式忽略占位 output_tokens。
    let placeholder_only = PartialUsage {
        output_tokens: Some(1),
        ..PartialUsage::default()
    };
    assert_eq!(project_message_start_usage(&placeholder_only), None);
    assert_eq!(
        project_partial_usage(&placeholder_only),
        Some(PartialUsageDto {
            output_tokens: Some(1),
            ..PartialUsageDto::default()
        })
    );

    let start_with_input = PartialUsage {
        input_tokens: Some(120),
        output_tokens: Some(99),
        cache_read_tokens: Some(40),
        ..PartialUsage::default()
    };
    assert_eq!(
        project_message_start_usage(&start_with_input),
        Some(PartialUsageDto {
            input_tokens: Some(120),
            cache_read_tokens: Some(40),
            ..PartialUsageDto::default()
        })
    );
}

#[test]
fn project_agent_event_drops_opaque_reasoning_and_redacts_tool_arguments() {
    let opaque = ReasoningOpaque {
        protocol: ProtocolKind::AnthropicMessages,
        payload: "opaque-signature-secret".into(),
        item_id: Some("rs_123".into()),
    };
    let hidden_delta = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 1,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ThinkingOpaque(opaque.clone()),
        },
    };
    assert_eq!(project_agent_event(&hidden_delta), None);

    let redacted_start = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 1,
        event: ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::RedactedThinking { opaque },
        },
    };
    assert_eq!(
        project_agent_event(&redacted_start),
        Some(ChatStreamEvent::RedactedThinking {
            step_index: 1,
            block_index: 2,
        })
    );
}

#[test]
fn terminal_shell_preference_parses_wire_strings_and_reuses_core_display_names() {
    assert_eq!(
        TerminalShellPreferenceDto::from_wire_str("pwsh"),
        Some(TerminalShellPreferenceDto::Pwsh)
    );
    assert_eq!(
        TerminalShellPreferenceDto::from_wire_str("windowsPowerShell"),
        Some(TerminalShellPreferenceDto::WindowsPowerShell)
    );
    assert_eq!(TerminalShellPreferenceDto::from_wire_str("cmd"), None);
    assert_eq!(TerminalShellPreferenceDto::from_wire_str("sh"), None);

    assert_eq!(
        TerminalShellPreferenceDto::Pwsh.display_name(),
        ShellKind::Pwsh.display_name()
    );
    assert_eq!(
        TerminalShellKindDto::from(ShellKind::GitBash),
        TerminalShellKindDto::GitBash
    );
}

#[test]
fn model_override_and_resolved_meta_supports_vision_contracts() {
    assert!(ModelOverrideDto::default().is_empty());

    let only_window = ModelOverrideDto {
        context_window: Some(128_000),
        ..ModelOverrideDto::default()
    };
    assert!(!only_window.is_empty());

    let omitted_ov = serde_json::to_value(ModelOverrideDto::default()).unwrap();
    assert_eq!(omitted_ov, json!({}));
    assert_eq!(
        serde_json::to_value(&only_window).unwrap(),
        json!({ "contextWindow": 128_000 })
    );

    // deny_unknown_fields：ModelOverrideDto 拒绝已移除的 displayName 与不支持手工覆写的 supportsVision
    for bad_ov in [
        json!({ "displayName": "Alias" }),
        json!({ "supportsVision": false }),
        json!({ "supportsVision": true }),
    ] {
        assert!(
            serde_json::from_value::<ModelOverrideDto>(bad_ov.clone()).is_err(),
            "ModelOverrideDto 必须拒绝未知/已移除字段：{bad_ov}"
        );
    }

    let meta_none = ResolvedModelMetaDto {
        context_window: 200_000,
        max_output_tokens: None,
        pricing: None,
        supports_vision: None,
    };
    assert_eq!(
        serde_json::to_value(&meta_none).unwrap(),
        json!({ "contextWindow": 200_000 })
    );

    let meta_vision = ResolvedModelMetaDto {
        context_window: 128_000,
        max_output_tokens: None,
        pricing: None,
        supports_vision: Some(true),
    };
    assert_eq!(
        serde_json::to_value(&meta_vision).unwrap(),
        json!({
            "contextWindow": 128_000,
            "supportsVision": true
        })
    );
    assert!(
        serde_json::from_value::<ResolvedModelMetaDto>(json!({
            "displayName": "Vision",
            "contextWindow": 128_000
        }))
        .is_err(),
        "ResolvedModelMetaDto 必须拒绝已移除的 displayName 字段"
    );
}

#[cfg(feature = "ts-export")]
#[test]
fn model_override_and_resolved_meta_export_optional_supports_vision_without_null() {
    use ts_rs::TS;

    let cfg = ts_rs::Config::default();
    let ov_ts = ModelOverrideDto::inline(&cfg);
    let meta_ts = ResolvedModelMetaDto::inline(&cfg);
    assert!(
        !ov_ts.contains("displayName") && !ov_ts.contains("supportsVision"),
        "ModelOverrideDto TS 声明不得导出 displayName 或 supportsVision：{ov_ts}"
    );
    assert!(
        !meta_ts.contains("displayName"),
        "ResolvedModelMetaDto TS 声明不得导出 displayName：{meta_ts}"
    );
    assert!(
        meta_ts.contains("supportsVision?: boolean"),
        "ResolvedModelMetaDto TS 声明缺少 optional supportsVision：{meta_ts}"
    );
    assert!(!ov_ts.contains("null") && !meta_ts.contains("null"));
}

fn contains_json_null(val: &serde_json::Value) -> bool {
    match val {
        serde_json::Value::Null => true,
        serde_json::Value::Array(items) => items.iter().any(contains_json_null),
        serde_json::Value::Object(map) => map.values().any(contains_json_null),
        _ => false,
    }
}

#[test]
fn image_attachment_dtos_redaction_and_zero_null_contract() {
    let img_input = ImageAttachmentInput::Inline {
        media_type: "image/png".into(),
        base64_data: "SECRET_BASE64_PAYLOAD_XYZ".into(),
    };
    assert!(!format!("{img_input:?}").contains("SECRET_BASE64_PAYLOAD_XYZ"));
    let blob_input = ImageAttachmentInput::BlobRef {
        sha256: "b".repeat(64),
    };
    assert_eq!(
        serde_json::to_value(&blob_input).unwrap(),
        json!({ "kind": "blob_ref", "sha256": "b".repeat(64) })
    );

    let picked_file = PickedImageFileDto {
        sha256: "c".repeat(64),
        media_type: "image/png".into(),
        width: 100,
        height: 80,
        byte_size: 2048,
    };
    let picked_val = serde_json::to_value(&picked_file).unwrap();
    assert!(!contains_json_null(&picked_val));
    assert_eq!(
        picked_val,
        json!({
            "sha256": "c".repeat(64),
            "mediaType": "image/png",
            "width": 100,
            "height": 80,
            "byteSize": 2048
        })
    );

    let att = SessionAttachmentDto {
        sha256: "a".repeat(64),
        media_type: "image/png".into(),
        byte_size: 2048,
        width: 100,
        height: 80,
    };
    let att_val = serde_json::to_value(&att).unwrap();
    assert!(!contains_json_null(&att_val));
    assert_eq!(
        att_val,
        json!({
            "sha256": "a".repeat(64),
            "mediaType": "image/png",
            "byteSize": 2048,
            "width": 100,
            "height": 80
        })
    );

    let ack_empty = StartRunAck {
        session_id: "s1".into(),
        run_id: "r1".into(),
        workspace_root: None,
        approval_mode: Default::default(),
        preset_id: None,
        attachments: Vec::new(),
    };
    assert!(
        serde_json::to_value(&ack_empty)
            .unwrap()
            .get("attachments")
            .is_none()
    );

    let msg_empty = ChatMessageDto {
        id: "m1".into(),
        role: ChatMessageRoleDto::User,
        content: "hi".into(),
        created_at_ms: 1,
        status: None,
        usage: None,
        steps: Vec::new(),
        attachments: Vec::new(),
    };
    assert!(
        serde_json::to_value(&msg_empty)
            .unwrap()
            .get("attachments")
            .is_none()
    );

    let picked_empty = PickedImageFilesDto {
        files: Vec::new(),
        rejected_count: 0,
        errors: Vec::new(),
    };
    let picked_val = serde_json::to_value(&picked_empty).unwrap();
    assert!(picked_val.get("errors").is_none());
    assert!(!contains_json_null(&picked_val));

    // deny_unknown_fields on all new *Input types
    assert!(
        serde_json::from_value::<ImageAttachmentInput>(json!({
            "kind": "inline", "mediaType": "image/png", "base64Data": "AA==", "extra": 1
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<ImageAttachmentInput>(json!({
            "kind": "blob_ref", "sha256": "a".repeat(64), "extra": 1
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<ImageAttachmentInput>(json!({
            "filename": "a.png", "mediaType": "image/png", "base64Data": "AA=="
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<ImageAttachmentInput>(json!({
            "kind": "blob_ref", "sha256": "a".repeat(64)
        }))
        .is_ok()
    );
    assert!(serde_json::from_value::<PickImageFilesInput>(json!({ "extra": 1 })).is_err());
    assert!(serde_json::from_value::<PickImageFilesInput>(json!({})).is_ok());
    assert!(
        serde_json::from_value::<ReadImageFilesInput>(json!({ "paths": ["/tmp/a.png"] })).is_ok()
    );
    assert!(
        serde_json::from_value::<ReadImageFilesInput>(
            json!({ "paths": ["/tmp/a.png"], "maxCount": 3 })
        )
        .is_ok()
    );
    assert!(
        serde_json::from_value::<ReadImageFilesInput>(json!({ "paths": [], "extra": 1 })).is_err()
    );
    assert!(serde_json::from_value::<ReadImageFilesInput>(json!({})).is_err());
    assert!(
        serde_json::from_value::<SendMessageInput>(json!({
            "sessionId": null,
            "content": "",
            "attachments": [
                { "kind": "blob_ref", "sha256": "a".repeat(64) },
                { "kind": "inline", "mediaType": "image/png", "base64Data": "AA==" }
            ]
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<SendMessageInput>(json!({
            "sessionId": null,
            "content": "看看图1",
            "attachments": [{ "kind": "inline", "mediaType": "image/png", "base64Data": "AA==" }],
            "referencedAttachmentIds": ["att-1"]
        }))
        .is_err()
    );

    let copy_inline = CopyImageInput {
        source: ImageAttachmentInput::Inline {
            media_type: "image/png".into(),
            base64_data: "SECRET_COPY_BASE64".into(),
        },
    };
    assert!(!format!("{copy_inline:?}").contains("SECRET_COPY_BASE64"));
    assert!(
        serde_json::from_value::<CopyImageInput>(json!({
            "source": { "kind": "blob_ref", "sha256": "a".repeat(64) }
        }))
        .is_ok()
    );
    assert!(serde_json::from_value::<CopyImageInput>(json!({})).is_err());
    assert!(
        serde_json::from_value::<CopyImageInput>(json!({
            "source": { "kind": "blob_ref", "sha256": "a".repeat(64) },
            "extra": 1
        }))
        .is_err()
    );

    let save_inline = SaveImageInput {
        source: ImageAttachmentInput::Inline {
            media_type: "image/png".into(),
            base64_data: "SECRET_SAVE_BASE64".into(),
        },
        suggested_name: Some("shot.png".into()),
    };
    assert!(!format!("{save_inline:?}").contains("SECRET_SAVE_BASE64"));
    assert!(
        serde_json::from_value::<SaveImageInput>(json!({
            "source": { "kind": "blob_ref", "sha256": "a".repeat(64) }
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<SaveImageInput>(json!({
            "source": { "kind": "blob_ref", "sha256": "a".repeat(64) },
            "suggestedName": null
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<SaveImageInput>(json!({
            "source": { "kind": "blob_ref", "sha256": "a".repeat(64) },
            "extra": true
        }))
        .is_err()
    );
    let save_ack_val = serde_json::to_value(SaveImageAck { saved: false }).unwrap();
    assert!(!contains_json_null(&save_ack_val));
    assert_eq!(save_ack_val, json!({ "saved": false }));
}

#[test]
fn tool_image_ref_dto_omits_host_path_and_base64() {
    // ToolOutputDto：彻底禁止 Base64 与宿主机绝对路径透出，支持统一 ToolImageRef 轻量化投影
    let sha = "a".repeat(64);
    let raw_out = ToolOutput {
        content: vec![
            ToolResultContent::Image(ImageSource::Base64 {
                media_type: "image/png".into(),
                data: "SECRET_RAW_BASE64".into(),
            }),
            ToolResultContent::ImageRef(ToolImageRef {
                sha256: sha.clone(),
                media_type: "image/webp".into(),
                width: 100,
                height: 80,
                byte_size: 1024,
            }),
        ],
        is_error: false,
        display_text: None,
    };
    let dto = ToolOutputDto::redacted(&raw_out);
    let dto_json = serde_json::to_value(&dto).unwrap();
    let dto_str = dto_json.to_string();
    assert!(!dto_str.contains("SECRET_RAW_BASE64"));
    assert!(!contains_json_null(&dto_json));
    assert_eq!(
        dto.content[0],
        ToolResultContentDto::Text {
            text: "[image image/png | omitted]".into()
        }
    );
    assert_eq!(
        dto_json["content"][1],
        json!({
            "type": "image_ref",
            "imageRef": {
                "sha256": sha,
                "mediaType": "image/webp",
                "width": 100,
                "height": 80,
                "byteSize": 1024
            }
        })
    );
}

#[cfg(feature = "ts-export")]
#[test]
fn attachment_dtos_export_clean_ts_without_null_outputs() {
    use ts_rs::TS;

    let cfg = ts_rs::Config::default();
    for decl in [
        SessionAttachmentDto::decl(&cfg),
        PickedImageFilesDto::decl(&cfg),
        StartRunAck::decl(&cfg),
        ChatMessageDto::decl(&cfg),
    ] {
        assert!(!decl.contains("null"), "输出 DTO 不得含 null：{decl}");
    }
    let session_att_ts = SessionAttachmentDto::decl(&cfg);
    assert!(
        session_att_ts.contains("sha256: string")
            && session_att_ts.contains("mediaType: string")
            && session_att_ts.contains("byteSize: number")
            && !session_att_ts.contains("filename")
            && !session_att_ts.contains("seqNo")
            && !session_att_ts.contains("id:"),
        "SessionAttachmentDto 必须仅导出轻量内容寻址元数据：{session_att_ts}"
    );
    let img_input_ts = ImageAttachmentInput::decl(&cfg);
    assert!(
        !img_input_ts.contains("filename")
            && img_input_ts.contains("\"blob_ref\"")
            && img_input_ts.contains("sha256: string")
            && img_input_ts.contains("\"inline\"")
            && img_input_ts.contains("mediaType: string")
            && img_input_ts.contains("base64Data: string"),
        "ImageAttachmentInput 必须按 BlobRef | Inline 联合导出：{img_input_ts}"
    );
    let picked_file_ts = PickedImageFileDto::decl(&cfg);
    assert!(
        !picked_file_ts.contains("filename")
            && !picked_file_ts.contains("base64Data")
            && picked_file_ts.contains("sha256: string")
            && picked_file_ts.contains("mediaType: string")
            && picked_file_ts.contains("byteSize: number"),
        "PickedImageFileDto 必须仅导出轻量元数据且不含 base64Data：{picked_file_ts}"
    );
    let read_input_ts = ReadImageFilesInput::decl(&cfg);
    assert!(
        read_input_ts.contains("paths: Array<string>")
            && read_input_ts.contains("maxCount?: number | null"),
        "ReadImageFilesInput 必须按契约导出 paths 与 optional = nullable maxCount：{read_input_ts}"
    );
    let pick_input_ts = PickImageFilesInput::decl(&cfg);
    assert!(
        pick_input_ts.contains("maxCount?: number | null"),
        "PickImageFilesInput.maxCount 必须按 optional = nullable 导出：{pick_input_ts}"
    );
    let img_src_ts = runtime_dto::ImageSourceDto::decl(&cfg);
    assert!(!img_src_ts.contains("base64") && img_src_ts.contains("url"));
    let tool_ref_ts = runtime_dto::ToolImageRefDto::decl(&cfg);
    assert!(
        tool_ref_ts.contains("sha256: string")
            && tool_ref_ts.contains("mediaType: string")
            && tool_ref_ts.contains("byteSize: number")
            && !tool_ref_ts.contains("kind")
            && !tool_ref_ts.contains("null")
    );
    let copy_input_ts = CopyImageInput::decl(&cfg);
    assert!(
        copy_input_ts.contains("source: ImageAttachmentInput") && !copy_input_ts.contains("null"),
        "CopyImageInput TS 声明不符：{copy_input_ts}"
    );
    let save_input_ts = SaveImageInput::decl(&cfg);
    assert!(
        save_input_ts.contains("source: ImageAttachmentInput")
            && save_input_ts.contains("suggestedName?: string | null"),
        "SaveImageInput TS 声明不符：{save_input_ts}"
    );
    let save_ack_ts = SaveImageAck::decl(&cfg);
    assert!(
        save_ack_ts.contains("saved: boolean") && !save_ack_ts.contains("null"),
        "SaveImageAck TS 声明不符：{save_ack_ts}"
    );
}

fn contains_empty_usage_object(val: &serde_json::Value) -> bool {
    match val {
        serde_json::Value::Array(items) => items.iter().any(contains_empty_usage_object),
        serde_json::Value::Object(map) => {
            matches!(map.get("usage"), Some(serde_json::Value::Object(u)) if u.is_empty())
                || map.values().any(contains_empty_usage_object)
        }
        _ => false,
    }
}

#[test]
fn compaction_dtos_and_events_redact_secrets_and_omit_nulls() {
    let record = CompactionRecord {
        id: "cmp-1".into(),
        session_id: "s1".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "包含 sk-ant-secret-summary-111 与 Authorization: Bearer tok_222".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("  ".into()),
            tokens_before: 100,
            tokens_after: 20,
            usage: None,
            cost_micro_usd: None,
            read_files: vec![],
            modified_files: vec![],
            focus_prompt: Some("focus Bearer tok_focus_333".into()),
            active_skill_ids: Vec::new(),
        },
        created_at_ms: 1_733_100_060_000,
    };
    let dto = SessionCompactionDto::from_record(&record);
    assert!(dto.model.is_none());
    assert!(!dto.summary_text.contains("sk-ant-secret-summary-111"));
    assert!(!dto.summary_text.contains("tok_222"));
    assert!(
        !dto.focus_prompt
            .as_deref()
            .unwrap()
            .contains("tok_focus_333")
    );

    assert!(
        serde_json::from_value::<ContextTokenBreakdownDto>(json!({
            "systemTokens": 0,
            "toolsTokens": 0,
            "summaryTokens": 0,
            "conversationTokens": 0,
            "toolIoTokens": 0,
            "mediaTokens": 0,
            "extra": 1
        }))
        .is_err()
    );

    let telemetry = ContextTelemetry {
        used_tokens: 64_000,
        breakdown: ContextTokenBreakdown {
            system_tokens: 1_800,
            tools_tokens: 3_200,
            summary_tokens: 6_400,
            conversation_tokens: 24_600,
            tool_io_tokens: 24_800,
            media_tokens: 3_200,
        },
        window_tokens: 200_000,
        window_tokens_known: true,
        input_budget_tokens: 168_000,
        auto_compact_threshold_tokens: 142_800,
        usage_source: ContextUsageSource::Exact,
        compaction_recommended: false,
        applied_micro_prune: true,
        applied_hard_truncate: false,
    };
    let status_val = serde_json::to_value(ContextStatusDto::from(telemetry)).unwrap();
    assert!(!contains_json_null(&status_val));

    let failed = project_agent_event(&AgentEvent::ContextCompactionFailed {
        session_id: "s1".into(),
        trigger_kind: CompactionTriggerKind::OverflowRecovery,
        error: "上下文压缩失败：sk-ant-api03-COMPACTION_SECRET_999".into(),
    })
    .expect("ContextCompactionFailed 必须投影");
    let raw = serde_json::to_string(&failed).unwrap();
    assert!(!raw.contains("sk-ant-api03-COMPACTION_SECRET_999"));
    assert!(raw.contains("[REDACTED]"));

    let status_ev = project_agent_event(&AgentEvent::ContextStatusUpdated {
        session_id: "s1".into(),
        step_index: 0,
        telemetry,
    })
    .expect("ContextStatusUpdated 必须投影");
    assert!(!contains_json_null(
        &serde_json::to_value(status_ev).unwrap()
    ));
}

#[test]
fn stream_events_redact_sgr_approval_and_tool_payloads() {
    let styled = project_agent_event(&AgentEvent::ToolCallFinished {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-term".into(),
        tool_name: "exec".into(),
        output: ToolOutput {
            content: vec![ToolResultContent::Text(
                "ok\ntoken=sk-ant-api03-SECRET1234567890".into(),
            )],
            is_error: false,
            display_text: Some(
                "\x1b[32mok\x1b[0m\ntoken=\x1b[31msk-ant-\x1b[0mapi03-SECRET1234567890".into(),
            ),
        },
        duration_ms: 85,
    })
    .expect("ToolCallFinished 必须投影");
    let styled_json = serde_json::to_string(&styled).unwrap();
    assert!(!styled_json.contains("SECRET1234567890"));
    assert!(styled_json.contains("[REDACTED]"));

    let approval_evs = [
        AgentEvent::ApprovalRequested {
            request: ApprovalRequest {
                session_id: "s1".into(),
                step_index: 0,
                prompt: ApprovalPrompt {
                    tool_use_id: "tu-app".into(),
                    tool_name: "exec".into(),
                    reason: "命令需确认 sk-ant-api03-APPROVALREASON12".into(),
                    remember_options: vec![RememberOption {
                        option_id: "cmd_prefix:git_status".into(),
                        label: "允许".into(),
                        payload: RememberPayload::CommandPrefix {
                            shell: ShellKind::GitBash,
                            prefix: vec!["git".into(), "status".into()],
                        },
                    }],
                },
                arguments: json!({
                    "command": "git status",
                    "api_key": "sk-ant-api03-APPROVALARGSECRET"
                }),
            },
        },
        AgentEvent::ApprovalResolved {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-app".into(),
            approved: false,
            reason: Some("用户拒绝 sk-ant-api03-DENYREASON9999".into()),
        },
    ];
    for ev in &approval_evs {
        let raw = serde_json::to_string(&project_agent_event(ev).unwrap()).unwrap();
        for leak in [
            "sk-ant-api03-APPROVALARGSECRET",
            "sk-ant-api03-APPROVALREASON12",
            "sk-ant-api03-DENYREASON9999",
        ] {
            assert!(!raw.contains(leak), "审批流事件泄露 {leak}");
        }
    }

    for channel in [ToolOutputChannel::Stdout, ToolOutputChannel::Stderr] {
        let delta = AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel,
            text: "partial\n".into(),
        };
        assert_eq!(project_agent_event(&delta), None);
    }

    let tool_res_url = project_agent_event(&AgentEvent::ToolCallFinished {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-img".into(),
        tool_name: "read".into(),
        output: ToolOutput {
            content: vec![
                ToolResultContent::Text("ghp_StreamLeak0123456789abcdefABCD".into()),
                ToolResultContent::Image(ImageSource::Url {
                    url: "https://u:p@img.example.com/a.png?X-Amz-Signature=sig".into(),
                }),
            ],
            is_error: true,
            display_text: None,
        },
        duration_ms: 42,
    })
    .unwrap();
    let res_raw = serde_json::to_string(&tool_res_url).unwrap();
    for leak in ["ghp_StreamLeak", "u:p@", "X-Amz-Signature=sig"] {
        assert!(!res_raw.contains(leak), "ToolCallFinished 泄露 {leak}");
    }
    if let ChatStreamEvent::ToolCallFinished {
        output: ToolOutputDto { content, .. },
        ..
    } = tool_res_url
    {
        assert!(
            matches!(&content[0], ToolResultContentDto::Text { text } if text.contains("[REDACTED]"))
        );
    }
}

#[test]
fn stream_events_omit_nulls_and_fold_model_finished_cost() {
    let make_completed =
        |effective: Option<&str>, resp_model: Option<&str>| AgentEvent::ModelCompleted {
            session_id: "s1".into(),
            step_index: 0,
            response: ModelResponse {
                id: Some("msg_secret_id".into()),
                model: resp_model.map(str::to_owned),
                content: vec![ContentBlock::Text {
                    text: "不应进 model_finished".into(),
                }],
                stop_reason: StopReason::EndTurn,
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    ..TokenUsage::default()
                },
            },
            model: effective.map(str::to_owned),
            first_token_ms: None,
            model_duration_ms: 88,
            cost_micro_usd: Some(0),
        };
    let rewritten = project_agent_event(&make_completed(Some("gpt-4o-mini"), None)).unwrap();
    assert!(matches!(
        rewritten,
        ChatStreamEvent::ModelFinished { model: Some(ref m), cost_micro_usd: Some(0), .. } if m == "gpt-4o-mini"
    ));
    let rewritten_json = serde_json::to_value(&rewritten).unwrap();
    assert_eq!(rewritten_json["costMicroUsd"], 0);
    assert!(rewritten_json.get("content").is_none());

    let fallback_resp =
        project_agent_event(&make_completed(Some("   "), Some("claude-sonnet-4-5"))).unwrap();
    assert!(matches!(
        fallback_resp,
        ChatStreamEvent::ModelFinished { model: Some(ref m), .. } if m == "claude-sonnet-4-5"
    ));
    let both_blank =
        serde_json::to_value(project_agent_event(&make_completed(Some("  "), Some(""))).unwrap())
            .unwrap();
    assert!(both_blank.get("model").is_none());
    assert!(!contains_json_null(&both_blank));

    let empty_step = TraceStepDto {
        id: "m1:step".into(),
        step_index: 0,
        model: None,
        duration_ms: None,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: None,
        usage: None,
        cost_micro_usd: None,
        thinking_text: None,
        has_redacted_thinking: None,
        text: None,
        tool_calls: Vec::new(),
        attempts: Vec::new(),
        error: None,
        status: TraceStepStatusDto::Completed,
    };
    let empty_step_val = serde_json::to_value(&empty_step).unwrap();
    assert!(!contains_json_null(&empty_step_val));
    assert!(!contains_empty_usage_object(&empty_step_val));
    assert!(empty_step_val.get("attempts").is_none());

    let env_none = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 0,
        event: ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            usage: TokenUsageDto::default(),
            finished_at_ms: 1_733_100_030_000,
            error: None,
        },
    };
    let env_val = serde_json::to_value(&env_none).unwrap();
    assert!(!contains_json_null(&env_val));
    assert!(!contains_empty_usage_object(&env_val));
}

#[test]
fn input_dtos_redact_debug_reject_legacy_fields_and_ipc_error_redacts_patterns() {
    let save: SaveProviderProfileInput = serde_json::from_value(json!({
        "id": "ant-relay",
        "name": "Anthropic 中转",
        "preset": "custom",
        "custom": { "protocol": "anthropic_messages", "baseUrl": "https://relay.example.com" },
        "apiKey": "sk-ant-secret-debug-check-999"
    }))
    .unwrap();
    assert_eq!(save.preset, ProviderPresetIdDto::Custom);
    assert_eq!(
        save.api_key.as_ref().map(SecretString::expose),
        Some("sk-ant-secret-debug-check-999")
    );
    let save_dbg = format!("{save:?}");
    assert!(!save_dbg.contains("sk-ant-secret-debug-check-999"));
    assert!(save_dbg.contains("[REDACTED]"));

    let sync_in: SyncProviderModelsInput = serde_json::from_value(json!({
        "preset": "openai",
        "apiKey": "sk-sync-secret-check-888"
    }))
    .unwrap();
    assert!(!format!("{sync_in:?}").contains("sk-sync-secret-check-888"));

    let probe_in: TestProviderModelInput = serde_json::from_value(json!({
        "preset": "anthropic",
        "apiKey": "sk-ant-probe-very-secret-9999",
        "model": "claude-sonnet-4-5"
    }))
    .unwrap();
    assert!(!format!("{probe_in:?}").contains("sk-ant-probe-very-secret-9999"));

    for bad_save in [
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "protocol": "anthropic_messages" }),
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "baseUrl": "https://api.anthropic.com" }),
        json!({ "id": "p1", "name": "P1", "preset": "deepseek", "systemRole": "system" }),
        json!({ "id": "p1", "name": "P1", "preset": "deepseek", "maxTokensParam": "max_tokens" }),
    ] {
        assert!(serde_json::from_value::<SaveProviderProfileInput>(bad_save).is_err());
    }
    assert!(
        serde_json::from_value::<SaveSecurityPolicyInput>(json!({
            "defaultMode": "auto_edit",
            "protectedPaths": [],
            "workspaceTrust": {}
        }))
        .is_err()
    );

    let complex_err = to_ipc_error(&CoreError::Provider {
        code: Some("authentication_error".into()),
        message: concat!(
            "sk-ant-api03-secret-99999 Bearer gw_bearer_token_123 ",
            "Bearer \"quoted_bearer_124\" x-api-key: raw_key_42 x-api-key=eq_key_55 ",
            "{\"x-api-key\": \"json_key_66\", \"authorization\": \"Bearer json_auth_77\"} ",
            "Authorization: Bearer \"quoted_auth_bearer_89\" Authorization: Basic 'quoted_basic_90'"
        )
        .into(),
        recovery: ProviderRecoveryAction::Fatal,
        status_code: Some(401),
        retry_after_ms: None,
    });
    for leak in [
        "sk-ant-api03-secret-99999",
        "gw_bearer_token_123",
        "quoted_bearer_124",
        "raw_key_42",
        "eq_key_55",
        "json_key_66",
        "json_auth_77",
        "quoted_auth_bearer_89",
        "quoted_basic_90",
    ] {
        assert!(!complex_err.message.contains(leak), "未擦除 {leak}");
    }
    assert_eq!(
        to_ipc_error(&CoreError::Credential {
            message: "x".into()
        })
        .code,
        IpcErrorCode::CredentialError
    );
    assert_eq!(
        to_ipc_error(&CoreError::Storage {
            message: "x".into()
        })
        .code,
        IpcErrorCode::StorageError
    );
    assert_eq!(
        to_ipc_error(&CoreError::Internal {
            message: "internal sk-internal-123456".into()
        })
        .code,
        IpcErrorCode::InternalError
    );
    assert_eq!(
        serde_json::to_value(StopReasonDto::Other("x".into())).unwrap(),
        json!({ "kind": "other", "value": "x" })
    );

    // T-139：ToolCallFinished 中的 ToolImageRef 投影仅保留扁平元数据且不含 kind。
    let sha = "f".repeat(64);
    let img_ref_event = AgentEvent::ToolCallFinished {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-img".into(),
        tool_name: "read".into(),
        output: ToolOutput {
            content: vec![ToolResultContent::ImageRef(ToolImageRef {
                sha256: sha.clone(),
                media_type: "image/png".into(),
                width: 10,
                height: 20,
                byte_size: 128,
            })],
            is_error: false,
            display_text: None,
        },
        duration_ms: 5,
    };
    let projected_ref = serde_json::to_value(project_agent_event(&img_ref_event).unwrap()).unwrap();
    assert_eq!(
        projected_ref["output"]["content"][0]["imageRef"],
        json!({
            "sha256": sha,
            "mediaType": "image/png",
            "width": 10,
            "height": 20,
            "byteSize": 128
        })
    );
}

#[test]
fn default_model_and_reasoning_effort_dto_contract_and_removed_fields() {
    assert_eq!(DefaultModelModeDto::default(), DefaultModelModeDto::Recent);
    assert_eq!(
        serde_json::to_value(DefaultModelModeDto::Recent).unwrap(),
        json!("recent")
    );
    assert_eq!(
        serde_json::to_value(DefaultModelModeDto::Manual).unwrap(),
        json!("manual")
    );

    let policy_recent: SetDefaultModelPolicyInput =
        serde_json::from_value(json!({ "mode": "recent" })).unwrap();
    assert_eq!(policy_recent.mode, DefaultModelModeDto::Recent);
    assert_eq!(policy_recent.default_model, None);

    let policy_manual: SetDefaultModelPolicyInput = serde_json::from_value(json!({
        "mode": "manual",
        "defaultModel": { "profileId": "p1", "model": "m1" }
    }))
    .unwrap();
    assert_eq!(policy_manual.mode, DefaultModelModeDto::Manual);
    assert_eq!(
        policy_manual.default_model,
        Some(ModelRefDto {
            profile_id: "p1".into(),
            model: "m1".into(),
        })
    );
    assert!(
        serde_json::from_value::<SetDefaultModelPolicyInput>(json!({
            "mode": "recent",
            "extra": true
        }))
        .is_err()
    );

    let effort_null: SetDefaultReasoningEffortInput =
        serde_json::from_value(json!({ "effort": null })).unwrap();
    assert_eq!(effort_null.effort, None);
    let effort_high: SetDefaultReasoningEffortInput =
        serde_json::from_value(json!({ "effort": "high" })).unwrap();
    assert_eq!(effort_high.effort, Some(ReasoningEffortDto::High));
    assert!(
        serde_json::from_value::<SetDefaultReasoningEffortInput>(json!({
            "effort": "high",
            "extra": 1
        }))
        .is_err()
    );

    // SaveProviderProfileInput 已移除 activate 与 preferredModel，传入应因 deny_unknown_fields 失败。
    assert!(
        serde_json::from_value::<SaveProviderProfileInput>(json!({
            "id": "p1",
            "name": "P1",
            "preset": "anthropic"
        }))
        .is_ok()
    );
    for removed in [
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "activate": true }),
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "preferredModel": "m1" }),
    ] {
        assert!(
            serde_json::from_value::<SaveProviderProfileInput>(removed.clone()).is_err(),
            "SaveProviderProfileInput 必须拒绝已移除字段：{removed}"
        );
    }

    let status = RuntimeStatusDto {
        platform: PlatformDto::Windows,
        active_profile_id: Some("p1".into()),
        active_model: Some("m1".into()),
        default_model_mode: DefaultModelModeDto::Manual,
        default_model: Some(ModelRefDto {
            profile_id: "p1".into(),
            model: "m1".into(),
        }),
        reasoning_effort: Some(ReasoningEffortDto::Medium),
        default_reasoning_effort: Some(ReasoningEffortDto::High),
        supported_reasoning_efforts: vec![ReasoningEffortDto::High],
        profiles: vec![],
        provider_presets: vec![],
        favorite_models: vec![],
        recent_models: vec![],
        max_steps: None,
        auto_compact_enabled: true,
        auto_compact_threshold_percent: 85,
    };
    let status_val = serde_json::to_value(&status).unwrap();
    assert_eq!(status_val["defaultModelMode"], json!("manual"));
    assert_eq!(
        status_val["defaultModel"],
        json!({ "profileId": "p1", "model": "m1" })
    );
    assert_eq!(status_val["reasoningEffort"], json!("medium"));
    assert_eq!(status_val["defaultReasoningEffort"], json!("high"));
}

#[cfg(feature = "ts-export")]
#[test]
fn default_model_and_reasoning_effort_dtos_export_clean_ts() {
    use ts_rs::TS;

    let cfg = ts_rs::Config::default();
    let mode_ts = DefaultModelModeDto::decl(&cfg);
    assert!(
        mode_ts.contains("\"recent\"") && mode_ts.contains("\"manual\""),
        "DefaultModelMode TS 声明不符：{mode_ts}"
    );
    let policy_ts = SetDefaultModelPolicyInput::decl(&cfg);
    assert!(
        policy_ts.contains("mode: DefaultModelMode")
            && policy_ts.contains("defaultModel: ModelRefDto | null"),
        "SetDefaultModelPolicyInput TS 声明不符：{policy_ts}"
    );
    let effort_ts = SetDefaultReasoningEffortInput::decl(&cfg);
    assert!(
        effort_ts.contains("effort: ReasoningEffort | null"),
        "SetDefaultReasoningEffortInput TS 声明不符：{effort_ts}"
    );
    let save_ts = SaveProviderProfileInput::decl(&cfg);
    assert!(
        !save_ts.contains("activate") && !save_ts.contains("preferredModel"),
        "SaveProviderProfileInput 不得再导出 activate 或 preferredModel：{save_ts}"
    );
    let status_ts = RuntimeStatusDto::decl(&cfg);
    assert!(
        status_ts.contains("defaultModelMode: DefaultModelMode")
            && status_ts.contains("defaultModel: ModelRefDto | null")
            && status_ts.contains("defaultReasoningEffort: ReasoningEffort | null"),
        "RuntimeStatusDto TS 声明缺少新字段：{status_ts}"
    );
}

#[test]
fn workspace_content_trust_dtos_enforce_wire_format_is_empty_and_deny_unknown_fields() {
    assert_eq!(
        serde_json::to_value(WorkspaceContentTrustDto::Trusted).unwrap(),
        json!("trusted")
    );
    assert_eq!(
        serde_json::to_value(WorkspaceContentTrustDto::Untrusted).unwrap(),
        json!("untrusted")
    );
    for bad in [json!("Trusted"), json!("allow"), json!(""), json!(true)] {
        assert!(serde_json::from_value::<WorkspaceContentTrustDto>(bad).is_err());
    }

    let input: SetWorkspaceContentTrustInput = serde_json::from_value(json!({
        "workspaceRoot": "/repo/app",
        "decision": "trusted"
    }))
    .unwrap();
    assert_eq!(input.workspace_root, "/repo/app");
    assert_eq!(input.decision, WorkspaceContentTrustDto::Trusted);
    for bad in [
        json!({ "workspaceRoot": "/repo/app", "decision": "trusted", "extra": 1 }),
        json!({ "workspaceRoot": "/repo/app", "decision": "trusted", "allowedTools": ["read"] }),
        json!({ "workspaceRoot": "/repo/app" }),
        json!({ "decision": "untrusted" }),
    ] {
        assert!(
            serde_json::from_value::<SetWorkspaceContentTrustInput>(bad.clone()).is_err(),
            "SetWorkspaceContentTrustInput 必须拒绝非法或含未知字段入参：{bad}"
        );
    }

    let empty = WorkspaceTrustEntryDto::default();
    assert!(empty.is_empty());
    let empty_val = serde_json::to_value(&empty).unwrap();
    assert!(empty_val.get("contentTrust").is_none());
    assert!(!contains_json_null(&empty_val));

    let from_null: WorkspaceTrustEntryDto =
        serde_json::from_value(json!({ "contentTrust": null })).unwrap();
    assert!(from_null.is_empty());
    assert_eq!(from_null.content_trust, None);

    let trusted_only = WorkspaceTrustEntryDto {
        content_trust: Some(WorkspaceContentTrustDto::Trusted),
        ..WorkspaceTrustEntryDto::default()
    };
    assert!(!trusted_only.is_empty());
    assert_eq!(
        serde_json::to_value(&trusted_only).unwrap()["contentTrust"],
        json!("trusted")
    );
    let untrusted_only = WorkspaceTrustEntryDto {
        content_trust: Some(WorkspaceContentTrustDto::Untrusted),
        ..WorkspaceTrustEntryDto::default()
    };
    assert!(!untrusted_only.is_empty());
    assert_eq!(
        serde_json::to_value(&untrusted_only).unwrap()["contentTrust"],
        json!("untrusted")
    );

    let revoke_ct: RevokeWorkspaceTrustInput = serde_json::from_value(json!({
        "workspaceKey": "/repo/app",
        "target": { "kind": "content_trust" }
    }))
    .unwrap();
    assert_eq!(revoke_ct.target, RevokeTrustTargetDto::ContentTrust);
    assert_eq!(
        serde_json::to_value(&RevokeTrustTargetDto::ContentTrust).unwrap(),
        json!({ "kind": "content_trust" })
    );
    assert!(
        serde_json::from_value::<WorkspaceTrustEntryDto>(json!({
            "contentTrust": "trusted",
            "extra": true
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<RevokeWorkspaceTrustInput>(json!({
            "workspaceKey": "/repo/app",
            "target": { "kind": "content_trust" },
            "extra": true
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<RevokeTrustTargetDto>(json!({ "kind": "unknown_target" }))
            .is_err()
    );

    for bad_policy in [
        json!({ "defaultMode": "auto_edit", "protectedPaths": [], "workspaceTrust": {} }),
        json!({ "defaultMode": "auto_edit", "protectedPaths": [], "contentTrust": "trusted" }),
    ] {
        assert!(
            serde_json::from_value::<SaveSecurityPolicyInput>(bad_policy.clone()).is_err(),
            "SaveSecurityPolicyInput 必须拒绝 workspaceTrust/contentTrust：{bad_policy}"
        );
    }
}

#[cfg(feature = "ts-export")]
#[test]
fn workspace_content_trust_dtos_export_clean_ts() {
    use ts_rs::TS;

    let cfg = ts_rs::Config::default();
    let trust_ts = WorkspaceContentTrustDto::decl(&cfg);
    assert!(
        trust_ts.contains("\"trusted\"") && trust_ts.contains("\"untrusted\""),
        "WorkspaceContentTrust TS 声明不符：{trust_ts}"
    );
    let input_ts = SetWorkspaceContentTrustInput::decl(&cfg);
    assert!(
        input_ts.contains("workspaceRoot: string")
            && input_ts.contains("decision: WorkspaceContentTrust")
            && !input_ts.contains("null"),
        "SetWorkspaceContentTrustInput TS 声明不符：{input_ts}"
    );
    let entry_ts = WorkspaceTrustEntryDto::decl(&cfg);
    assert!(
        entry_ts.contains("contentTrust?: WorkspaceContentTrust") && !entry_ts.contains("null"),
        "WorkspaceTrustEntryDto TS 声明不符：{entry_ts}"
    );
    let revoke_ts = RevokeTrustTargetDto::decl(&cfg);
    assert!(
        revoke_ts.contains("\"content_trust\""),
        "RevokeTrustTarget TS 声明缺少 content_trust：{revoke_ts}"
    );
}

#[test]
fn prompt_dtos_enforce_deny_unknown_fields_and_omit_nulls() {
    use agent_core::ApprovalMode;
    use runtime_dto::{
        EffectivePromptPreviewDto, GetEffectivePromptPreviewInput, ListPresetsResultDto,
        PresetSummaryDto, PromptAssetScopeDto, PromptDiagnosticDto, PromptDiagnosticSeverityDto,
        PromptLayerDto, PromptSegmentKindDto, PromptSegmentPreviewDto, PromptSourceDto,
        SessionSummaryDto, SetSessionPresetInput, SystemPromptBreakdownDto,
    };

    assert!(
        serde_json::from_value::<SetSessionPresetInput>(json!({
            "sessionId": "s1",
            "presetId": "code-assistant",
            "extra": true
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<GetEffectivePromptPreviewInput>(json!({
            "sessionId": "s1",
            "extra": 1
        }))
        .is_err()
    );
    let clear_preset: SetSessionPresetInput = serde_json::from_value(json!({
        "sessionId": "s1",
        "presetId": null
    }))
    .unwrap();
    assert_eq!(clear_preset.preset_id, None);
    let send_with_preset: SendMessageInput = serde_json::from_value(json!({
        "sessionId": null,
        "content": "hello",
        "presetId": "code-assistant"
    }))
    .unwrap();
    assert_eq!(
        send_with_preset.preset_id.as_deref(),
        Some("code-assistant")
    );

    let list_res = ListPresetsResultDto {
        default_preset_id: None,
        presets: vec![PresetSummaryDto {
            id: "code-assistant".into(),
            name: "代码助手".into(),
            description: "代码助手".into(),
            scope: PromptAssetScopeDto::Builtin,
            readonly: true,
            default_model: None,
            default_reasoning_effort: None,
            default_approval_mode: None,
            allowed_tools: None,
            allowed_skills: None,
        }],
    };
    let list_val = serde_json::to_value(&list_res).unwrap();
    assert!(!list_val.to_string().contains("null"), "{list_val}");

    let preview = EffectivePromptPreviewDto {
        cache_key: "abc".into(),
        requested_preset_id: None,
        effective_preset: None,
        workspace_root: None,
        workspace_trusted: false,
        external_instructions_enabled: true,
        approval_mode: ApprovalMode::AutoEdit,
        local_date: "2026-12-14".into(),
        effective_tools: vec![],
        skill_index: vec![],
        context_fingerprint: None,
        segments: vec![PromptSegmentPreviewDto {
            kind: PromptSegmentKindDto::Static,
            text: "core".into(),
            estimated_tokens: 10,
            block_count: 1,
        }],
        turn_context_preview:
            "<runtime_context>\nDate: 2026-12-14\nApproval Mode: auto_edit\n</runtime_context>"
                .into(),
        breakdown: SystemPromptBreakdownDto {
            l0_core_tokens: 10,
            workspace_context_tokens: 5,
            total_tokens: 15,
            ..Default::default()
        },
        sources: vec![PromptSourceDto {
            layer: PromptLayerDto::GlobalRulesL1,
            scope: PromptAssetScopeDto::Global,
            source_path: "rules/a.md".into(),
            original_bytes: 12,
            kept_bytes: 12,
            truncated: false,
        }],
        diagnostics: vec![PromptDiagnosticDto {
            code: "rule_truncated".into(),
            severity: PromptDiagnosticSeverityDto::Warning,
            message: "truncated".into(),
            source_path: None,
            original_bytes: Some(9000),
            kept_bytes: Some(8192),
        }],
    };
    let preview_val = serde_json::to_value(&preview).unwrap();
    assert!(!preview_val.to_string().contains("null"), "{preview_val}");
    assert!(preview_val.get("skillIndex").is_none());
    assert_eq!(
        preview_val["turnContextPreview"],
        "<runtime_context>\nDate: 2026-12-14\nApproval Mode: auto_edit\n</runtime_context>"
    );
    assert_eq!(preview_val["breakdown"]["workspaceContextTokens"], 5);

    let parsed_send: SendMessageInput = serde_json::from_value(json!({
        "content": "hello",
        "explicitSkills": ["code-review", "deploy-check"]
    }))
    .unwrap();
    assert_eq!(
        parsed_send.explicit_skills,
        vec!["code-review", "deploy-check"]
    );
    let default_send: SendMessageInput = serde_json::from_value(json!({
        "content": "hi"
    }))
    .unwrap();
    assert!(default_send.explicit_skills.is_empty());

    let mut preview_with_skill = preview;
    preview_with_skill.skill_index = vec![runtime_dto::EffectiveSkillSummaryDto {
        id: "code-review".into(),
        display_name: "Code Review".into(),
        description: "Review diffs".into(),
        scope: PromptAssetScopeDto::Workspace,
        manual_only: true,
    }];
    preview_with_skill.breakdown.skill_index_tokens = 42;
    preview_with_skill.turn_context_preview =
        "<runtime_context>\nDate: 2026-12-14\n</runtime_context>".into();
    let skill_preview_val = serde_json::to_value(&preview_with_skill).unwrap();
    assert!(!skill_preview_val.to_string().contains("null"));
    assert_eq!(skill_preview_val["skillIndex"][0]["id"], "code-review");
    assert_eq!(skill_preview_val["breakdown"]["skillIndexTokens"], 42);
    assert_eq!(
        skill_preview_val["turnContextPreview"],
        "<runtime_context>\nDate: 2026-12-14\n</runtime_context>"
    );

    let record = agent_core::SessionRecord {
        id: "s-p".into(),
        title: "t".into(),
        model: None,
        workspace_root: None,
        approval_mode: ApprovalMode::AutoEdit,
        preset_id: Some("code-assistant".into()),
        created_at_ms: 1,
        updated_at_ms: 2,
    };
    let summary = SessionSummaryDto::from_record_with_cost(record, false, None);
    assert_eq!(summary.preset_id.as_deref(), Some("code-assistant"));
}

#[cfg(feature = "ts-export")]
#[test]
fn prompt_dtos_export_clean_ts_without_bigint_or_null_outputs() {
    use runtime_dto::{
        EffectivePromptPreviewDto, EffectiveSkillSummaryDto, GetEffectivePromptPreviewInput,
        ListPresetsResultDto, PresetSummaryDto, PromptAssetScopeDto, PromptDiagnosticDto,
        PromptDiagnosticSeverityDto, PromptLayerDto, PromptSegmentKindDto, PromptSegmentPreviewDto,
        PromptSourceDto, SessionSummaryDto, SetSessionPresetInput, SystemPromptBreakdownDto,
    };
    use ts_rs::TS;

    let cfg = ts_rs::Config::default();
    for decl in [
        PromptAssetScopeDto::decl(&cfg),
        PromptDiagnosticSeverityDto::decl(&cfg),
        PromptLayerDto::decl(&cfg),
        PromptSegmentKindDto::decl(&cfg),
        PresetSummaryDto::decl(&cfg),
        ListPresetsResultDto::decl(&cfg),
        PromptDiagnosticDto::decl(&cfg),
        PromptSourceDto::decl(&cfg),
        PromptSegmentPreviewDto::decl(&cfg),
        SystemPromptBreakdownDto::decl(&cfg),
        EffectiveSkillSummaryDto::decl(&cfg),
        EffectivePromptPreviewDto::decl(&cfg),
        SessionSummaryDto::decl(&cfg),
        StartRunAck::decl(&cfg),
    ] {
        assert!(!decl.contains("bigint"), "导出含禁止的 bigint：{decl}");
        assert!(!decl.contains("null"), "输出 DTO 不得含 null：{decl}");
    }
    assert!(SessionSummaryDto::decl(&cfg).contains("presetId?: string"));
    assert!(StartRunAck::decl(&cfg).contains("presetId?: string"));
    assert!(SendMessageInput::decl(&cfg).contains("presetId?: string | null"));
    assert!(SendMessageInput::decl(&cfg).contains("explicitSkills?: Array<string>"));
    assert!(
        EffectivePromptPreviewDto::decl(&cfg)
            .contains("skillIndex?: Array<EffectiveSkillSummaryDto>")
    );
    assert!(EffectivePromptPreviewDto::decl(&cfg).contains("turnContextPreview: string"));
    assert!(PromptSegmentKindDto::decl(&cfg).contains("\"static\""));
    assert!(PromptSegmentKindDto::decl(&cfg).contains("\"session\""));
    assert!(!PromptSegmentKindDto::decl(&cfg).contains("\"dynamic\""));
    assert!(!PromptLayerDto::decl(&cfg).contains("\"dynamic_l3\""));
    assert!(SystemPromptBreakdownDto::decl(&cfg).contains("workspaceContextTokens: number"));
    assert!(!SystemPromptBreakdownDto::decl(&cfg).contains("dynamicTailTokens"));
    assert!(SetSessionPresetInput::decl(&cfg).contains("presetId?: string | null"));
    assert!(GetEffectivePromptPreviewInput::decl(&cfg).contains("sessionId?: string | null"));
}

#[test]
fn prompt_management_dtos_enforce_deny_unknown_fields_closed_dir_enum_and_zero_nulls() {
    use agent_core::ApprovalMode;
    use runtime_dto::{
        GetPromptAssetsSnapshotInput, ImportSkillDirectoryInput, ImportSkillDirectoryResultDto,
        OpenPromptAssetsDirInput, PresetAssetDto, ProfileAssetDto, PromptAssetDeleteInput,
        PromptAssetDirKind, PromptAssetSaveInput, PromptAssetScopeDto, PromptAssetsSnapshotDto,
        PromptSettingsDto, ReasoningEffortDto, RuleSummaryDto, SkillContextModeDto,
        SkillInvocationModeDto, SkillSummaryDto, TemplateArgSpecDto, TemplateSummaryDto,
        UpdatePromptSettingsInput,
    };

    assert_eq!(IpcError::conflict("x").code, IpcErrorCode::Conflict);

    // 闭集目录枚举仅接受 5 个枚举值且拒绝未知字段/路径字符串
    for (wire, expected) in [
        ("root", PromptAssetDirKind::Root),
        ("presets", PromptAssetDirKind::Presets),
        ("rules", PromptAssetDirKind::Rules),
        ("skills", PromptAssetDirKind::Skills),
        ("templates", PromptAssetDirKind::Templates),
    ] {
        let parsed: OpenPromptAssetsDirInput =
            serde_json::from_value(json!({ "kind": wire })).unwrap();
        assert_eq!(parsed.kind, expected);
    }
    for bad_dir in [
        json!({ "kind": "/etc/passwd" }),
        json!({ "kind": "../skills" }),
        json!({ "kind": "root", "path": "C:/" }),
    ] {
        assert!(serde_json::from_value::<OpenPromptAssetsDirInput>(bad_dir).is_err());
    }

    assert!(serde_json::from_value::<GetPromptAssetsSnapshotInput>(json!({})).is_ok());
    assert!(serde_json::from_value::<GetPromptAssetsSnapshotInput>(json!({ "extra": 1 })).is_err());

    assert!(
        serde_json::from_value::<UpdatePromptSettingsInput>(json!({
            "defaultPresetId": null,
            "externalInstructionsEnabled": false,
            "extendedPromptCacheTtl": true
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<UpdatePromptSettingsInput>(json!({
            "externalInstructionsEnabled": true,
            "extra": 1
        }))
        .is_err()
    );

    let save_preset: PromptAssetSaveInput = serde_json::from_value(json!({
        "kind": "preset",
        "id": "writer",
        "name": "写作",
        "description": "结构清晰",
        "enabled": true,
        "body": "正文",
        "defaultApprovalMode": "read_only"
    }))
    .unwrap();
    assert!(matches!(save_preset, PromptAssetSaveInput::Preset { .. }));
    assert!(
        serde_json::from_value::<PromptAssetSaveInput>(json!({
            "kind": "profile",
            "enabled": true,
            "body": "hi",
            "extra": 1
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<PromptAssetSaveInput>(json!({
            "kind": "skill",
            "id": "x"
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<PromptAssetDeleteInput>(json!({
            "kind": "profile",
            "id": "x"
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<PromptAssetDeleteInput>(json!({
            "kind": "preset",
            "id": "p1",
            "extra": 1
        }))
        .is_err()
    );
    assert!(serde_json::from_value::<PromptAssetDeleteInput>(json!({ "kind": "profile" })).is_ok());
    assert!(
        serde_json::from_value::<PromptAssetDeleteInput>(json!({
            "kind": "rule",
            "id": "r1",
            "scope": "workspace"
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<ImportSkillDirectoryInput>(json!({
            "sourceDir": "/tmp/skill",
            "extra": true
        }))
        .is_err()
    );

    let snapshot = PromptAssetsSnapshotDto {
        workspace_root: None,
        workspace_trusted: false,
        settings: PromptSettingsDto {
            default_preset_id: None,
            external_instructions_enabled: true,
            extended_prompt_cache_ttl: false,
        },
        profile: Some(ProfileAssetDto {
            enabled: true,
            body: "偏好简洁".into(),
            source_path: "profile.md".into(),
        }),
        presets: vec![PresetAssetDto {
            id: "code-assistant".into(),
            name: "代码助手".into(),
            description: "代码".into(),
            scope: PromptAssetScopeDto::Builtin,
            readonly: true,
            enabled: true,
            body: "kernel".into(),
            source_path: None,
            default_model: None,
            default_reasoning_effort: Some(ReasoningEffortDto::High),
            default_approval_mode: Some(ApprovalMode::AutoEdit),
            allowed_tools: None,
            allowed_skills: None,
        }],
        rules: vec![RuleSummaryDto {
            id: "r1".into(),
            title: "R1".into(),
            description: String::new(),
            enabled: true,
            scope: PromptAssetScopeDto::Global,
            readonly: false,
            source_path: "rules/r1.md".into(),
            paths: vec![],
            body: "body".into(),
        }],
        skills: vec![SkillSummaryDto {
            id: "s1".into(),
            name: "s1".into(),
            display_name: "S1".into(),
            description: "desc".into(),
            scope: PromptAssetScopeDto::Global,
            readonly: false,
            source_path: "skills/s1/SKILL.md".into(),
            compatibility: None,
            icon: None,
            domains: vec![],
            invocation: SkillInvocationModeDto::ManualOnly,
            required_tools: vec![],
            restricted_tools: None,
            missing_tools: vec![],
            context_mode: SkillContextModeDto::Inline,
        }],
        templates: vec![TemplateSummaryDto {
            id: "t1".into(),
            title: "T1".into(),
            description: String::new(),
            scope: PromptAssetScopeDto::Global,
            readonly: false,
            source_path: "templates/t1.md".into(),
            args: vec![TemplateArgSpecDto {
                name: "topic".into(),
                label: None,
                description: None,
                default_value: None,
                required: true,
            }],
            body: "hello {{topic}}".into(),
        }],
        diagnostics: vec![],
    };
    let snap_val = serde_json::to_value(&snapshot).unwrap();
    assert!(!contains_json_null(&snap_val), "{snap_val}");

    let import_res = ImportSkillDirectoryResultDto {
        skill: snapshot.skills[0].clone(),
        file_count: 2,
        total_bytes: 512,
        replaced_existing: false,
    };
    assert!(!contains_json_null(
        &serde_json::to_value(&import_res).unwrap()
    ));
}

#[cfg(feature = "ts-export")]
#[test]
fn prompt_management_dtos_export_clean_ts_without_bigint_or_null_outputs() {
    use runtime_dto::{
        ImportSkillDirectoryInput, ImportSkillDirectoryResultDto, OpenPromptAssetsDirInput,
        PresetAssetDto, ProfileAssetDto, PromptAssetDeleteInput, PromptAssetDirKind,
        PromptAssetSaveInput, PromptAssetsSnapshotDto, PromptSettingsDto, RuleSummaryDto,
        SkillContextModeDto, SkillInvocationModeDto, SkillSummaryDto, TemplateArgSpecDto,
        TemplateSummaryDto, UpdatePromptSettingsInput,
    };
    use ts_rs::TS;

    let cfg = ts_rs::Config::default();
    for decl in [
        PromptAssetDirKind::decl(&cfg),
        SkillInvocationModeDto::decl(&cfg),
        SkillContextModeDto::decl(&cfg),
        PromptSettingsDto::decl(&cfg),
        ProfileAssetDto::decl(&cfg),
        PresetAssetDto::decl(&cfg),
        RuleSummaryDto::decl(&cfg),
        SkillSummaryDto::decl(&cfg),
        TemplateArgSpecDto::decl(&cfg),
        TemplateSummaryDto::decl(&cfg),
        PromptAssetsSnapshotDto::decl(&cfg),
        ImportSkillDirectoryResultDto::decl(&cfg),
    ] {
        assert!(!decl.contains("bigint"), "导出含禁止的 bigint：{decl}");
        assert!(!decl.contains("null"), "输出 DTO 不得含 null：{decl}");
    }
    assert!(OpenPromptAssetsDirInput::decl(&cfg).contains("kind: PromptAssetDirKind"));
    assert!(PromptSettingsDto::decl(&cfg).contains("extendedPromptCacheTtl: boolean"));
    assert!(UpdatePromptSettingsInput::decl(&cfg).contains("defaultPresetId?: string | null"));
    assert!(UpdatePromptSettingsInput::decl(&cfg).contains("extendedPromptCacheTtl: boolean"));
    assert!(ImportSkillDirectoryInput::decl(&cfg).contains("overwrite?: boolean"));
    assert!(PromptAssetSaveInput::decl(&cfg).contains("\"template\""));
    assert!(PromptAssetDeleteInput::decl(&cfg).contains("\"skill\""));
}

#[test]
fn error_category_mapping_covers_http_and_sse_auth_billing_and_trace_attempt_contracts() {
    // 1. Auth：HTTP 401/403、无 status_code 的 SSE 鉴权错误码、CoreError::Credential 与 missing_api_key
    for (status, code) in [
        (Some(401), None),
        (Some(403), Some("forbidden")),
        (None, Some("authentication_error")),
        (None, Some("invalid_api_key")),
        (None, Some("permission_denied")),
    ] {
        let mapped = to_ipc_error(&CoreError::Provider {
            code: code.map(str::to_owned),
            message: "unauthorized".into(),
            recovery: ProviderRecoveryAction::Fatal,
            retry_after_ms: None,
            status_code: status,
        });
        assert_eq!(
            mapped.category,
            Some(ErrorCategoryDto::Auth),
            "status={status:?} code={code:?}"
        );
        assert!(!mapped.retryable);
        assert_eq!(mapped.retry_after_ms, None);
    }

    let cred = to_ipc_error(&CoreError::Credential {
        message: "keychain locked".into(),
    });
    assert_eq!(cred.code, IpcErrorCode::CredentialError);
    assert_eq!(cred.category, Some(ErrorCategoryDto::Auth));
    assert!(!cred.retryable);

    let missing_key = IpcError::missing_api_key("缺少 API Key");
    assert_eq!(missing_key.code, IpcErrorCode::MissingApiKey);
    assert_eq!(missing_key.category, Some(ErrorCategoryDto::Auth));
    assert!(!missing_key.retryable);

    // 2. Billing：覆盖三类计费/配额耗尽码（无论带 429 或无 status_code SSE）
    for (status, code) in [
        (Some(429), "insufficient_quota"),
        (None, "quota_exceeded"),
        (None, "billing_hard_limit_reached"),
    ] {
        let mapped = to_ipc_error(&CoreError::Provider {
            code: Some(code.into()),
            message: "billing limit".into(),
            recovery: ProviderRecoveryAction::Fatal,
            retry_after_ms: Some(5_000),
            status_code: status,
        });
        assert_eq!(mapped.category, Some(ErrorCategoryDto::Billing));
        assert!(!mapped.retryable);
        assert_eq!(mapped.retry_after_ms, None);
    }

    // 3. Transient / RateLimited / ContextOverflow / Fatal 映射与 retry_after_ms 透传
    let transient = to_ipc_error(&CoreError::Provider {
        code: Some("stream_idle_timeout".into()),
        message: "idle".into(),
        recovery: ProviderRecoveryAction::TransientTransport,
        retry_after_ms: Some(1_500),
        status_code: Some(503),
    });
    assert_eq!(transient.category, Some(ErrorCategoryDto::Transient));
    assert!(transient.retryable);
    assert_eq!(transient.retry_after_ms, Some(1_500));

    let rate_limited = to_ipc_error(&CoreError::Provider {
        code: Some("rate_limit_exceeded".into()),
        message: "too fast".into(),
        recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
        retry_after_ms: Some(90_000),
        status_code: Some(429),
    });
    assert_eq!(rate_limited.category, Some(ErrorCategoryDto::RateLimited));
    assert!(rate_limited.retryable);
    assert_eq!(rate_limited.retry_after_ms, Some(90_000));
    let rl_json = serde_json::to_value(&rate_limited).unwrap();
    assert_eq!(rl_json["category"], "rate_limited");
    assert_eq!(rl_json["retryAfterMs"], 90_000);
    assert!(!contains_json_null(&rl_json));

    let overflow = to_ipc_error(&CoreError::Provider {
        code: Some("context_length_exceeded".into()),
        message: "too long".into(),
        recovery: ProviderRecoveryAction::ContextOverflow,
        retry_after_ms: None,
        status_code: Some(400),
    });
    assert_eq!(overflow.category, Some(ErrorCategoryDto::ContextOverflow));
    assert!(!overflow.retryable);

    let fatal = to_ipc_error(&CoreError::Provider {
        code: Some("invalid_request_error".into()),
        message: "bad param".into(),
        recovery: ProviderRecoveryAction::Fatal,
        retry_after_ms: None,
        status_code: Some(400),
    });
    assert_eq!(fatal.category, Some(ErrorCategoryDto::Fatal));
    assert!(!fatal.retryable);

    let invalid_val = serde_json::to_value(IpcError::invalid_input("bad")).unwrap();
    assert!(invalid_val.get("category").is_none());
    assert!(invalid_val.get("retryAfterMs").is_none());
    assert!(!contains_json_null(&invalid_val));

    // 4. TraceAttemptDto 脱敏与零 null；SessionDetailDto.resumable 序列化
    let attempt = TraceAttemptDto::redacted(&TraceAttemptRecord {
        attempt_index: 0,
        model: "claude-sonnet-4-5".into(),
        status: TraceAttemptStatus::Failed,
        error_code: Some("stream_disconnected".into()),
        error_message: Some("drop with sk-ant-api03-ATTEMPTSECRET123".into()),
        duration_ms: 420,
        first_token_ms: Some(85),
        had_partial_output: true,
        created_at_ms: 1_733_100_000_000,
    });
    assert_eq!(attempt.status, TraceAttemptStatusDto::Failed);
    let attempt_val = serde_json::to_value(&attempt).unwrap();
    assert_eq!(attempt_val["attemptIndex"], 0);
    assert_eq!(attempt_val["status"], "failed");
    assert_eq!(attempt_val["hadPartialOutput"], true);
    assert_eq!(attempt_val["firstTokenMs"], 85);
    assert!(!attempt_val.to_string().contains("ATTEMPTSECRET123"));
    assert!(!contains_json_null(&attempt_val));

    let detail = SessionDetailDto {
        session: SessionSummaryDto {
            id: "s1".into(),
            title: "T".into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            preset_id: None,
            created_at_ms: 1,
            updated_at_ms: 2,
            is_active: false,
            cost_micro_usd: None,
        },
        messages: Vec::new(),
        is_active: false,
        resumable: true,
        compactions: Vec::new(),
        context_status: None,
        cost_summary: None,
    };
    let detail_val = serde_json::to_value(&detail).unwrap();
    assert_eq!(detail_val["resumable"], true);
    assert!(!contains_json_null(&detail_val));

    // T-168：resume_session / skip_retry_wait 命令 DTO 契约（camelCase、deny_unknown_fields、零 null）。
    let resume_in: ResumeSessionInput =
        serde_json::from_value(json!({ "sessionId": "s-1" })).unwrap();
    assert_eq!(resume_in.session_id, "s-1");
    assert!(
        serde_json::from_value::<ResumeSessionInput>(json!({ "sessionId": "s-1", "extra": 1 }))
            .is_err()
    );
    assert!(serde_json::from_value::<ResumeSessionInput>(json!({})).is_err());

    let skip_minimal: SkipRetryWaitInput =
        serde_json::from_value(json!({ "sessionId": "s-1" })).unwrap();
    assert_eq!(skip_minimal.run_id, None);
    let skip_minimal_val = serde_json::to_value(&skip_minimal).unwrap();
    assert_eq!(skip_minimal_val, json!({ "sessionId": "s-1" }));
    assert!(!contains_json_null(&skip_minimal_val));

    let skip_with_run: SkipRetryWaitInput =
        serde_json::from_value(json!({ "sessionId": "s-1", "runId": "r-1" })).unwrap();
    assert_eq!(skip_with_run.run_id.as_deref(), Some("r-1"));
    assert!(
        serde_json::from_value::<SkipRetryWaitInput>(json!({
            "sessionId": "s-1",
            "runId": "r-1",
            "extra": true
        }))
        .is_err()
    );

    let skip_ack_val = serde_json::to_value(SkipRetryWaitAck { accepted: true }).unwrap();
    assert_eq!(skip_ack_val, json!({ "accepted": true }));
    assert!(!contains_json_null(&skip_ack_val));
}

#[cfg(feature = "ts-export")]
#[test]
fn resilience_dtos_export_clean_ts_without_bigint_or_null() {
    use ts_rs::TS;

    let cfg = ts_rs::Config::default();
    for decl in [
        ErrorCategoryDto::decl(&cfg),
        IpcError::decl(&cfg),
        ProviderRecoveryActionDto::decl(&cfg),
        RetryResolutionDto::decl(&cfg),
        TraceAttemptStatusDto::decl(&cfg),
        TraceAttemptDto::decl(&cfg),
        TraceStepDto::decl(&cfg),
        SessionDetailDto::decl(&cfg),
        ChatStreamEvent::decl(&cfg),
        ResumeSessionInput::decl(&cfg),
        SkipRetryWaitInput::decl(&cfg),
        SkipRetryWaitAck::decl(&cfg),
    ] {
        assert!(!decl.contains("bigint"), "导出含禁止的 bigint：{decl}");
        assert!(!decl.contains("null"), "输出 DTO 不得含 null：{decl}");
    }
    let ipc_err_ts = IpcError::decl(&cfg);
    assert!(ipc_err_ts.contains("category?: ErrorCategoryDto"));
    assert!(ipc_err_ts.contains("retryAfterMs?: number"));
    let detail_ts = SessionDetailDto::decl(&cfg);
    assert!(detail_ts.contains("resumable: boolean"));
    let step_ts = TraceStepDto::decl(&cfg);
    assert!(step_ts.contains("attempts?: Array<TraceAttemptDto>"));
    let resume_in_ts = ResumeSessionInput::decl(&cfg);
    assert!(resume_in_ts.contains("sessionId: string"));
    let skip_in_ts = SkipRetryWaitInput::decl(&cfg);
    assert!(skip_in_ts.contains("sessionId: string") && skip_in_ts.contains("runId?: string"));
    let skip_ack_ts = SkipRetryWaitAck::decl(&cfg);
    assert!(skip_ack_ts.contains("accepted: boolean"));
}
