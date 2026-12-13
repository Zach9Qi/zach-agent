//! `runtime-dto` 独立契约测试：脱敏投影、部分用量折叠、Shell 偏好解析与 `IpcError` 映射。

use agent_core::{
    AgentEvent, CoreError, ImageSource, ModelStreamEvent, PartialUsage, ProtocolKind,
    ReasoningOpaque, ShellKind, StreamBlockDelta, StreamBlockKind, ToolImageRef, ToolOutput,
    ToolResultContent,
};
use runtime_dto::{
    AttachmentDataDto, AttachmentDataStatusDto, ChatMessageDto, ChatMessageRoleDto,
    ChatStreamEvent, GetAttachmentDataInput, ImageAttachmentInput, ImageDropEventDto, IpcError,
    IpcErrorCode, ModelOverrideDto, PartialUsageDto, PickImageFilesInput, PickedImageFileDto,
    PickedImageFilesDto, ResolvedModelMetaDto, SendMessageInput, SessionAttachmentDto, StartRunAck,
    TerminalShellKindDto, TerminalShellPreferenceDto, TerminalWriteInput, ToolOutputDto,
    ToolResultContentDto, non_blank_model, project_agent_event, project_message_start_usage,
    project_partial_usage, to_ipc_error,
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
        retryable: true,
        code: Some("rate_limit".into()),
    });
    assert_eq!(provider_err.code, IpcErrorCode::ProviderError);
    assert!(provider_err.retryable);
    assert!(!provider_err.message.contains("SECRETVALUE"));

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

    let only_false = ModelOverrideDto {
        supports_vision: Some(false),
        ..ModelOverrideDto::default()
    };
    let only_true = ModelOverrideDto {
        supports_vision: Some(true),
        ..ModelOverrideDto::default()
    };
    assert!(!only_false.is_empty());
    assert!(!only_true.is_empty());

    let omitted_ov = serde_json::to_value(ModelOverrideDto::default()).unwrap();
    assert_eq!(omitted_ov, json!({}));
    assert_eq!(
        serde_json::to_value(&only_false).unwrap(),
        json!({ "supportsVision": false })
    );

    let meta_none = ResolvedModelMetaDto {
        display_name: None,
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
        display_name: Some("Vision".into()),
        context_window: 128_000,
        max_output_tokens: None,
        pricing: None,
        supports_vision: Some(true),
    };
    assert_eq!(
        serde_json::to_value(&meta_vision).unwrap(),
        json!({
            "displayName": "Vision",
            "contextWindow": 128_000,
            "supportsVision": true
        })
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
        ov_ts.contains("supportsVision?: boolean"),
        "ModelOverrideDto TS 声明缺少 optional supportsVision：{ov_ts}"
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
fn image_attachment_and_retention_dtos_redaction_and_zero_null_contract() {
    let img_input = ImageAttachmentInput {
        filename: "pic.png".into(),
        media_type: "image/png".into(),
        base64_data: "SECRET_BASE64_PAYLOAD_XYZ".into(),
    };
    assert!(!format!("{img_input:?}").contains("SECRET_BASE64_PAYLOAD_XYZ"));

    let picked_file = PickedImageFileDto {
        filename: "pic.png".into(),
        media_type: "image/png".into(),
        width: 100,
        height: 80,
        byte_size: 2048,
        base64_data: "SECRET_PICKED_PAYLOAD_XYZ".into(),
    };
    assert!(!format!("{picked_file:?}").contains("SECRET_PICKED_PAYLOAD_XYZ"));

    let data_active = AttachmentDataDto {
        status: AttachmentDataStatusDto::Active,
        data_url: Some("data:image/png;base64,SECRET_DATA_URL_XYZ".into()),
    };
    assert!(!format!("{data_active:?}").contains("SECRET_DATA_URL_XYZ"));
    let data_missing = AttachmentDataDto {
        status: AttachmentDataStatusDto::Missing,
        data_url: None,
    };
    let missing_val = serde_json::to_value(&data_missing).unwrap();
    assert_eq!(missing_val, json!({ "status": "missing" }));
    assert!(!contains_json_null(&missing_val));

    let att = SessionAttachmentDto {
        id: "att-1".into(),
        seq_no: 1,
        message_seq: 0,
        filename: "pic.png".into(),
        media_type: "image/png".into(),
        byte_size: 2048,
        width: 100,
        height: 80,
        created_at_ms: 1_700_000_000_000,
    };
    let att_val = serde_json::to_value(&att).unwrap();
    assert!(!contains_json_null(&att_val));
    assert!(att_val.get("expiredAtMs").is_none());

    let ack_empty = StartRunAck {
        session_id: "s1".into(),
        run_id: "r1".into(),
        workspace_root: None,
        approval_mode: Default::default(),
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

    let drop_ev = ImageDropEventDto::Drop {
        files: vec![picked_file],
        rejected_count: 1,
        errors: Vec::new(),
    };
    let drop_val = serde_json::to_value(&drop_ev).unwrap();
    assert_eq!(drop_val["kind"], "drop");
    assert_eq!(drop_val["rejectedCount"], 1);
    assert!(drop_val.get("errors").is_none());
    assert!(!contains_json_null(&drop_val));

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
            "filename": "a.png", "mediaType": "image/png", "base64Data": "AA==", "extra": 1
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<GetAttachmentDataInput>(json!({
            "sessionId": "s1", "attachmentId": "a1", "extra": 1
        }))
        .is_err()
    );
    assert!(serde_json::from_value::<PickImageFilesInput>(json!({ "extra": 1 })).is_err());
    assert!(serde_json::from_value::<PickImageFilesInput>(json!({})).is_ok());
    assert!(serde_json::from_value::<SendMessageInput>(json!({
        "sessionId": null,
        "content": "",
        "attachments": [{ "filename": "a.png", "mediaType": "image/png", "base64Data": "AA==" }],
        "referencedAttachmentIds": ["att-1"]
    }))
    .is_ok());
}

#[test]
fn tool_image_ref_dto_omits_host_path_and_base64() {
    // ToolOutputDto：彻底禁止 Base64 与宿主机绝对路径透出，支持 ImageRef 轻量化投影
    let raw_out = ToolOutput {
        content: vec![
            ToolResultContent::Image(ImageSource::Base64 {
                media_type: "image/png".into(),
                data: "SECRET_RAW_BASE64".into(),
            }),
            ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                path: "/Users/alice/secret_repo/sub/pic.png".into(),
                display_path: "sub/pic.png".into(),
                media_type: "image/png".into(),
                width: 64,
                height: 32,
                byte_size: 512,
            }),
            ToolResultContent::ImageRef(ToolImageRef::Attachment {
                attachment_id: "tool-att-9".into(),
                media_type: "image/webp".into(),
                width: 100,
                height: 80,
                byte_size: 1024,
                source_label: None,
            }),
        ],
        is_error: false,
        display_text: None,
    };
    let dto = ToolOutputDto::redacted(&raw_out);
    let dto_json = serde_json::to_value(&dto).unwrap();
    let dto_str = dto_json.to_string();
    assert!(!dto_str.contains("SECRET_RAW_BASE64"));
    assert!(!dto_str.contains("/Users/alice/secret_repo"));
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
                "kind": "local_file",
                "displayPath": "sub/pic.png",
                "mediaType": "image/png",
                "width": 64,
                "height": 32,
                "byteSize": 512
            }
        })
    );
    assert_eq!(
        dto_json["content"][2],
        json!({
            "type": "image_ref",
            "imageRef": {
                "kind": "attachment",
                "attachmentId": "tool-att-9",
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
        AttachmentDataDto::decl(&cfg),
        PickedImageFilesDto::decl(&cfg),
        ImageDropEventDto::decl(&cfg),
        StartRunAck::decl(&cfg),
        ChatMessageDto::decl(&cfg),
    ] {
        assert!(!decl.contains("null"), "输出 DTO 不得含 null：{decl}");
    }
    let drop_ts = ImageDropEventDto::decl(&cfg);
    assert!(
        drop_ts.contains("rejectedCount") && drop_ts.contains("kind"),
        "ImageDropEventDto 字段名未按 camelCase/kind 导出：{drop_ts}"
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
        tool_ref_ts.contains("local_file")
            && tool_ref_ts.contains("displayPath")
            && tool_ref_ts.contains("attachmentId")
            && !tool_ref_ts.contains("null")
    );
}
