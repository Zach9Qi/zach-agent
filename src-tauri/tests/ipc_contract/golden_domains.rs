use agent_core::{
    AgentEvent, ApprovalMode, ApprovalPrompt, ApprovalRequest, ContentBlock, Message,
    PathAccessKind, RememberOption, RememberPayload, RememberScope, Role, RunOutcome,
    SessionRecord, ShellKind, StopReason, StoredMessage, TokenUsage, TraceEntry, TraceStepStatus,
    TurnOutcomeRecord,
};
use agent_runtime::{
    ApprovalDecisionDto, AuthModeDto, ChatStreamEnvelope, ChatStreamEvent, CommandPrefixRuleDto,
    CustomConnectionDto, DEFAULT_PROTECTED_PATHS, DeleteProviderProfileInput, FlatModelPricingDto,
    IpcError, MetadataSourceDto, ModelOverrideDto, ModelPricingDto, ModelRefDto, PlatformDto,
    ProtocolKindDto, ProviderPresetIdDto, ProviderProfileDto, ReasoningEffortDto,
    RefreshProviderModelsInput, ResolveApprovalAck, ResolveApprovalInput, ResolvedModelMetaDto,
    RevokeTrustTargetDto, RevokeWorkspaceTrustInput, RewindAffectedFileDto, RewindFileActionDto,
    RewindPreviewDto, RewindSessionInput, RewindSessionResultDto, RunFinishedOutcomeDto,
    RuntimeStatusDto, SaveProviderProfileInput, SaveSecurityPolicyInput, SecurityPolicyDto,
    SessionDetailDto, SessionSummaryDto, SetActiveModelInput, SetMaxStepsInput,
    SetModelFavoriteInput, SetReasoningEffortInput, SetSessionApprovalModeInput,
    SetSessionWorkspaceInput, SetTerminalShellInput, SyncProviderModelsInput,
    SyncProviderModelsResult, TerminalShellKindDto, TerminalShellOptionDto,
    TerminalShellPreferenceDto, TerminalShellSyntaxDto, TerminalShellsDto, TestProviderModelInput,
    TestProviderModelResult, TokenUsageDto, WorkspaceExtraDirDto, WorkspaceTrustEntryDto,
    list_provider_preset_dtos, project_agent_event, project_session_detail,
};
use serde_json::{Value, json};

use super::support::{assert_no_json_null, golden_fixture, plain_session, sorted_keys, user_q};

fn golden_runtime_status_dto() -> RuntimeStatusDto {
    RuntimeStatusDto {
        platform: PlatformDto::Windows,
        active_profile_id: Some("ant-main".into()),
        active_model: Some("claude-sonnet-4-5".into()),
        reasoning_effort: Some(ReasoningEffortDto::High),
        supported_reasoning_efforts: vec![
            ReasoningEffortDto::Low,
            ReasoningEffortDto::Medium,
            ReasoningEffortDto::High,
            ReasoningEffortDto::XHigh,
            ReasoningEffortDto::Max,
        ],
        favorite_models: vec![ModelRefDto {
            profile_id: "ant-main".into(),
            model: "claude-sonnet-4-5".into(),
        }],
        recent_models: vec![
            ModelRefDto {
                profile_id: "ant-main".into(),
                model: "claude-sonnet-4-5".into(),
            },
            ModelRefDto {
                profile_id: "resp-official".into(),
                model: "gpt-5".into(),
            },
        ],
        max_steps: Some(32),
        auto_compact_enabled: true,
        auto_compact_threshold_percent: 85,
        provider_presets: list_provider_preset_dtos(),
        profiles: vec![
            ProviderProfileDto {
                id: "ant-main".into(),
                name: "Anthropic 主账号".into(),
                preset: ProviderPresetIdDto::Anthropic,
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: "https://api.anthropic.com".into(),
                custom: None,
                max_output_tokens: Some(8192),
                synced_models: vec!["claude-sonnet-4-5".into()],
                custom_models: vec!["claude-opus-4-1".into()],
                supports_model_listing: true,
                api_key_configured: true,
                model_overrides: Default::default(),
                resolved_models: std::collections::BTreeMap::from([
                    (
                        "claude-opus-4-1".into(),
                        ResolvedModelMetaDto {
                            display_name: None,
                            context_window: 200_000,
                            context_window_source: MetadataSourceDto::CatalogInferred,
                            max_output_tokens: None,
                            pricing: None,
                            pricing_source: None,
                        },
                    ),
                    (
                        "claude-sonnet-4-5".into(),
                        ResolvedModelMetaDto {
                            display_name: None,
                            context_window: 200_000,
                            context_window_source: MetadataSourceDto::CatalogInferred,
                            max_output_tokens: None,
                            pricing: None,
                            pricing_source: None,
                        },
                    ),
                ]),
            },
            ProviderProfileDto {
                id: "chat-relay".into(),
                name: "OpenAI Chat 网关".into(),
                preset: ProviderPresetIdDto::Custom,
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://relay.example.com".into(),
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://relay.example.com".into(),
                    auth_mode: None,
                    include_usage: Some(true),
                }),
                max_output_tokens: None,
                synced_models: vec!["deepseek-chat".into()],
                custom_models: Vec::new(),
                supports_model_listing: true,
                api_key_configured: false,
                model_overrides: Default::default(),
                resolved_models: std::collections::BTreeMap::from([(
                    "deepseek-chat".into(),
                    ResolvedModelMetaDto {
                        display_name: None,
                        context_window: 128_000,
                        context_window_source: MetadataSourceDto::CatalogInferred,
                        max_output_tokens: None,
                        pricing: None,
                        pricing_source: None,
                    },
                )]),
            },
            ProviderProfileDto {
                id: "resp-official".into(),
                name: "OpenAI Responses".into(),
                preset: ProviderPresetIdDto::Openai,
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: "https://api.openai.com".into(),
                custom: None,
                max_output_tokens: None,
                synced_models: vec!["gpt-5".into()],
                custom_models: vec!["o4-mini".into()],
                supports_model_listing: true,
                api_key_configured: true,
                model_overrides: Default::default(),
                resolved_models: std::collections::BTreeMap::from([
                    (
                        "gpt-5".into(),
                        ResolvedModelMetaDto {
                            display_name: Some("GPT-5".into()),
                            context_window: 400_000,
                            context_window_source: MetadataSourceDto::Catalog,
                            max_output_tokens: Some(128_000),
                            pricing: Some(ModelPricingDto {
                                input_per_million: 1.25,
                                output_per_million: 10.0,
                                cache_read_per_million: Some(0.125),
                                cache_write_per_million: None,
                                context_tiers: Vec::new(),
                            }),
                            pricing_source: Some(MetadataSourceDto::Catalog),
                        },
                    ),
                    (
                        "o4-mini".into(),
                        ResolvedModelMetaDto {
                            display_name: None,
                            context_window: 200_000,
                            context_window_source: MetadataSourceDto::CatalogInferred,
                            max_output_tokens: None,
                            pricing: None,
                            pricing_source: None,
                        },
                    ),
                ]),
            },
        ],
    }
}

#[test]
fn workspace_and_approval_dtos_align_with_golden_fixture() {
    let golden = golden_fixture();

    let ws_input: SetSessionWorkspaceInput =
        serde_json::from_value(golden["setSessionWorkspaceInput"].clone())
            .expect("黄金 SetSessionWorkspaceInput 应反序列化成功");
    assert_eq!(ws_input.session_id, "sess-golden-1");
    assert_eq!(ws_input.workspace_root.as_deref(), Some("/repo/zach-agent"));
    assert!(
        serde_json::from_value::<SetSessionWorkspaceInput>(json!({
            "sessionId": "s1",
            "workspace_root": "/repo"
        }))
        .is_err(),
        "SetSessionWorkspaceInput 必须拒绝 snake_case 或未知字段"
    );

    let ws_summary = SessionSummaryDto::from_record(
        SessionRecord {
            id: "sess-golden-ws".into(),
            title: "绑定工作区会话".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: Some("/repo/zach-agent".into()),
            created_at_ms: 1_733_300_000_000,
            updated_at_ms: 1_733_300_050_000,
            approval_mode: ApprovalMode::AutoEdit,
        },
        false,
    );
    assert_eq!(
        serde_json::to_value(&ws_summary).unwrap(),
        golden["sessionSummaryWithWorkspace"]
    );

    let mode_input: SetSessionApprovalModeInput =
        serde_json::from_value(golden["setSessionApprovalModeInput"].clone())
            .expect("黄金 SetSessionApprovalModeInput 应反序列化成功");
    assert_eq!(mode_input.session_id, "sess-golden-1");
    assert_eq!(mode_input.approval_mode, ApprovalMode::ReadOnly);
    assert!(
        serde_json::from_value::<SetSessionApprovalModeInput>(json!({
            "sessionId": "s1",
            "approvalMode": "auto_edit",
            "extra": 1
        }))
        .is_err(),
        "SetSessionApprovalModeInput 必须拒绝未知字段"
    );

    let resolve_input: ResolveApprovalInput =
        serde_json::from_value(golden["resolveApprovalInput"].clone())
            .expect("黄金 ResolveApprovalInput 应反序列化成功");
    assert_eq!(resolve_input.session_id, "sess-golden-1");
    assert_eq!(resolve_input.run_id, "run-golden-1");
    assert_eq!(resolve_input.tool_use_id, "tu-approval-1");
    assert_eq!(resolve_input.decision, ApprovalDecisionDto::ApproveOnce);
    assert_eq!(
        serde_json::from_value::<ResolveApprovalInput>(
            golden["resolveApprovalRememberInput"].clone()
        )
        .expect("ApproveAndRemember 黄金输入应反序列化成功")
        .decision,
        ApprovalDecisionDto::ApproveAndRemember {
            option_id: "cmd_prefix:git_status".into(),
            scope: RememberScope::Workspace,
        }
    );
    assert!(
        serde_json::from_value::<ResolveApprovalInput>(json!({
            "sessionId": "s1",
            "runId": "r1",
            "toolUseId": "tu-1",
            "decision": "once"
        }))
        .is_err(),
        "ResolveApprovalInput 必须拒绝旧字符串 ApprovalDecision"
    );
    assert!(
        serde_json::from_value::<ResolveApprovalInput>(json!({
            "sessionId": "s1",
            "runId": "r1",
            "toolUseId": "tu-1",
            "decision": { "kind": "approve_once" },
            "unexpected": 1
        }))
        .is_err(),
        "ResolveApprovalInput 必须拒绝未知字段"
    );
    assert_eq!(
        serde_json::to_value(ApprovalDecisionDto::ApproveOnce).unwrap(),
        json!({ "kind": "approve_once" })
    );
    assert_eq!(
        serde_json::to_value(ApprovalDecisionDto::ApproveAndRemember {
            option_id: "tool:mcp_search".into(),
            scope: RememberScope::Session,
        })
        .unwrap(),
        json!({
            "kind": "approve_and_remember",
            "optionId": "tool:mcp_search",
            "scope": "session"
        })
    );
    assert_eq!(
        serde_json::to_value(ApprovalDecisionDto::Deny {
            feedback: Some("请换用只读命令".into()),
        })
        .unwrap(),
        json!({ "kind": "deny", "feedback": "请换用只读命令" })
    );
    assert_eq!(
        serde_json::to_value(ResolveApprovalAck { resolved: true }).unwrap(),
        golden["resolveApprovalAck"]
    );
    assert_eq!(
        serde_json::to_value(IpcError::invalid_workspace("工作区目录不存在或无法访问")).unwrap(),
        golden["invalidWorkspaceError"]
    );
}

#[test]
fn approval_stream_events_align_with_golden_fixture_and_redact_secrets() {
    let golden = golden_fixture();

    let raw_events = [
        AgentEvent::ApprovalRequested {
            request: ApprovalRequest {
                session_id: "s1".into(),
                step_index: 0,
                prompt: ApprovalPrompt {
                    tool_use_id: "tu-approval-1".into(),
                    tool_name: "exec".into(),
                    reason: "命令需确认 sk-ant-api03-APPROVALREASON12".into(),
                    remember_options: vec![
                        RememberOption {
                            option_id: "cmd_prefix:git_status".into(),
                            label: "总是允许 `git status` 命令".into(),
                            payload: RememberPayload::CommandPrefix {
                                shell: ShellKind::GitBash,
                                prefix: vec!["git".into(), "status".into()],
                            },
                        },
                        RememberOption {
                            option_id: "ext_dir:read:0".into(),
                            label: "允许读取目录 `/tmp/shared`".into(),
                            payload: RememberPayload::ExternalDirectory {
                                canonical_dir: "/tmp/shared".into(),
                                access: PathAccessKind::Read,
                            },
                        },
                        RememberOption {
                            option_id: "tool:mcp_docs".into(),
                            label: "总是允许工具 `mcp_docs`".into(),
                            payload: RememberPayload::Tool {
                                tool_name: "mcp_docs".into(),
                            },
                        },
                    ],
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
            tool_use_id: "tu-approval-1".into(),
            approved: false,
            reason: Some("用户拒绝 sk-ant-api03-DENYREASON9999".into()),
        },
    ];
    let projected: Vec<Value> = raw_events
        .iter()
        .enumerate()
        .map(|(seq, ev)| {
            let env = ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: u64::try_from(seq).unwrap(),
                event: project_agent_event(ev).expect("审批事件必须投影"),
            };
            serde_json::to_value(env).unwrap()
        })
        .collect();
    assert_eq!(
        Value::Array(projected.clone()),
        golden["approvalStreamEvents"]
    );
    let raw_json = serde_json::to_string(&projected).unwrap();
    for leak in [
        "sk-ant-api03-APPROVALARGSECRET",
        "sk-ant-api03-APPROVALREASON12",
        "sk-ant-api03-DENYREASON9999",
    ] {
        assert!(
            !raw_json.contains(leak),
            "审批流事件泄露 `{leak}`：{raw_json}"
        );
    }
}

#[test]
fn multi_profile_runtime_status_and_model_actions_align_with_golden_fixture() {
    let golden = golden_fixture();
    let status = golden_runtime_status_dto();

    assert_eq!(
        serde_json::to_value(list_provider_preset_dtos()).unwrap(),
        golden["runtimeStatus"]["providerPresets"],
        "宿主静态预设注册表必须与黄金夹具 providerPresets 逐字段相等"
    );
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        golden["runtimeStatus"]
    );

    let save_profile: SaveProviderProfileInput =
        serde_json::from_value(golden["saveProviderProfileInput"].clone())
            .expect("黄金 SaveProviderProfileInput 应反序列化成功");
    assert_eq!(save_profile.id, "ant-relay");
    assert_eq!(save_profile.preset, ProviderPresetIdDto::Custom);
    assert_eq!(save_profile.activate, Some(true));
    assert_eq!(save_profile.max_output_tokens, None);
    assert_eq!(
        save_profile.model_overrides,
        std::collections::BTreeMap::from([(
            "claude-custom".to_owned(),
            ModelOverrideDto {
                display_name: Some("Claude Custom".into()),
                context_window: Some(128_000),
                max_output_tokens: Some(16_384),
                pricing: Some(FlatModelPricingDto {
                    input_per_million: 2.5,
                    output_per_million: 10.0,
                    cache_read_per_million: Some(0.25),
                    cache_write_per_million: None,
                }),
            }
        )])
    );
    assert_eq!(
        save_profile.custom,
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://relay.anthropic.example.com".into(),
            auth_mode: Some(AuthModeDto::Bearer),
            include_usage: None,
        })
    );

    let del_profile: DeleteProviderProfileInput =
        serde_json::from_value(golden["deleteProviderProfileInput"].clone()).unwrap();
    assert_eq!(del_profile.profile_id, "ant-relay");

    let set_active: SetActiveModelInput =
        serde_json::from_value(golden["setActiveModelInput"].clone()).unwrap();
    assert_eq!(set_active.profile_id, "resp-official");
    assert_eq!(set_active.model, "gpt-5");

    let set_effort: SetReasoningEffortInput =
        serde_json::from_value(golden["setReasoningEffortInput"].clone()).unwrap();
    assert_eq!(set_effort.effort, Some(ReasoningEffortDto::XHigh));
    let clear_effort: SetReasoningEffortInput =
        serde_json::from_value(golden["setReasoningEffortClearInput"].clone()).unwrap();
    assert_eq!(clear_effort.effort, None);
    assert!(
        serde_json::from_value::<SetReasoningEffortInput>(
            json!({ "effort": "high", "unknown": 1 })
        )
        .is_err(),
        "SetReasoningEffortInput 必须拒绝未知字段"
    );

    let set_fav: SetModelFavoriteInput =
        serde_json::from_value(golden["setModelFavoriteInput"].clone()).unwrap();
    assert_eq!(set_fav.profile_id, "ant-main");
    assert_eq!(set_fav.model, "claude-opus-4-1");
    assert!(set_fav.favorite);
    let remove_fav: SetModelFavoriteInput =
        serde_json::from_value(golden["setModelFavoriteRemoveInput"].clone()).unwrap();
    assert!(!remove_fav.favorite);
    assert!(
        serde_json::from_value::<SetModelFavoriteInput>(json!({
            "profileId": "ant-main",
            "model": "claude-opus-4-1",
            "favorite": true,
            "extra": 1
        }))
        .is_err(),
        "SetModelFavoriteInput 必须拒绝未知字段"
    );

    let set_steps: SetMaxStepsInput =
        serde_json::from_value(golden["setMaxStepsInput"].clone()).unwrap();
    assert_eq!(set_steps.max_steps, Some(32));
    let clear_steps: SetMaxStepsInput =
        serde_json::from_value(golden["setMaxStepsClearInput"].clone()).unwrap();
    assert_eq!(clear_steps.max_steps, None);
    assert!(
        serde_json::from_value::<SetMaxStepsInput>(json!({ "max_steps": 32 })).is_err(),
        "SetMaxStepsInput 必须拒绝 snake_case 或未知字段"
    );
}

#[test]
fn provider_sync_refresh_and_probe_dtos_align_with_golden_fixture() {
    let golden = golden_fixture();

    let sync_input: SyncProviderModelsInput =
        serde_json::from_value(golden["syncProviderModelsInput"].clone()).unwrap();
    assert_eq!(sync_input.profile_id.as_deref(), Some("ant-main"));
    assert_eq!(sync_input.preset, ProviderPresetIdDto::Anthropic);
    assert!(sync_input.custom.is_none());

    let sync_result = SyncProviderModelsResult {
        models: vec!["claude-sonnet-4-5".into(), "claude-opus-4-1".into()],
        resolved_models: std::collections::BTreeMap::from([
            (
                "claude-opus-4-1".into(),
                ResolvedModelMetaDto {
                    display_name: None,
                    context_window: 200_000,
                    context_window_source: MetadataSourceDto::CatalogInferred,
                    max_output_tokens: None,
                    pricing: None,
                    pricing_source: None,
                },
            ),
            (
                "claude-sonnet-4-5".into(),
                ResolvedModelMetaDto {
                    display_name: None,
                    context_window: 200_000,
                    context_window_source: MetadataSourceDto::CatalogInferred,
                    max_output_tokens: None,
                    pricing: None,
                    pricing_source: None,
                },
            ),
        ]),
    };
    assert_eq!(
        serde_json::to_value(&sync_result).unwrap(),
        golden["syncProviderModelsResult"]
    );

    let refresh_input: RefreshProviderModelsInput =
        serde_json::from_value(golden["refreshProviderModelsInput"].clone())
            .expect("黄金 RefreshProviderModelsInput 应反序列化成功");
    assert_eq!(refresh_input.profile_id, "ant-main");
    let refresh_serialized = serde_json::to_value(&refresh_input).unwrap();
    assert_eq!(sorted_keys(&refresh_serialized), ["profileId"]);
    assert_eq!(refresh_serialized, golden["refreshProviderModelsInput"]);
    for rejected_refresh in [
        json!({ "profile_id": "ant-main" }),
        json!({ "profileId": "ant-main", "extra": true }),
        json!({ "profileId": "ant-main", "apiKey": "sk-forbidden" }),
        json!({}),
    ] {
        assert!(
            serde_json::from_value::<RefreshProviderModelsInput>(rejected_refresh.clone()).is_err(),
            "RefreshProviderModelsInput 必须拒绝蛇形字段、未知字段或缺失必填字段：{rejected_refresh}"
        );
    }

    let test_model_input: TestProviderModelInput =
        serde_json::from_value(golden["testProviderModelInput"].clone())
            .expect("黄金 TestProviderModelInput 应反序列化成功");
    assert_eq!(test_model_input.profile_id.as_deref(), Some("ant-main"));
    assert_eq!(test_model_input.preset, ProviderPresetIdDto::Anthropic);
    assert_eq!(test_model_input.model, "claude-sonnet-4-5");
    assert!(test_model_input.custom.is_none());
    assert!(test_model_input.api_key.is_none());

    let secret_probe: TestProviderModelInput = serde_json::from_value(json!({
        "preset": "anthropic",
        "apiKey": "sk-ant-probe-very-secret-9999",
        "model": "claude-sonnet-4-5"
    }))
    .expect("带临时 apiKey 的 TestProviderModelInput 应反序列化成功");
    let probe_debug = format!("{secret_probe:?}");
    assert!(
        !probe_debug.contains("sk-ant-probe-very-secret-9999"),
        "TestProviderModelInput Debug 不得输出明文密钥：{probe_debug}"
    );
    assert!(probe_debug.contains("[REDACTED]"));

    for rejected_probe in [
        json!({ "profile_id": "ant-main", "preset": "anthropic", "model": "claude-sonnet-4-5" }),
        json!({ "preset": "anthropic", "api_key": "sk-1", "model": "claude-sonnet-4-5" }),
        json!({ "preset": "anthropic", "model": "claude-sonnet-4-5", "extra": true }),
        json!({ "preset": "anthropic" }),
    ] {
        assert!(
            serde_json::from_value::<TestProviderModelInput>(rejected_probe.clone()).is_err(),
            "TestProviderModelInput 必须拒绝蛇形字段、未知字段或缺失必填字段：{rejected_probe}"
        );
    }

    let test_model_result = TestProviderModelResult {
        model: "claude-sonnet-4-5".into(),
        latency_ms: 318,
    };
    let test_result_json = serde_json::to_value(&test_model_result).unwrap();
    assert_eq!(sorted_keys(&test_result_json), ["latencyMs", "model"]);
    assert_eq!(test_result_json, golden["testProviderModelResult"]);
}

#[test]
fn security_policy_dtos_align_with_golden_fixture() {
    let golden = golden_fixture();

    let security_policy = SecurityPolicyDto {
        default_mode: ApprovalMode::AutoEdit,
        protected_paths: DEFAULT_PROTECTED_PATHS
            .iter()
            .map(|p| (*p).to_owned())
            .collect(),
        default_protected_paths: DEFAULT_PROTECTED_PATHS
            .iter()
            .map(|p| (*p).to_owned())
            .collect(),
        workspace_trust: std::collections::BTreeMap::from([(
            "/repo/zach-agent".into(),
            WorkspaceTrustEntryDto {
                command_prefixes: vec![CommandPrefixRuleDto {
                    shell: ShellKind::GitBash,
                    prefix: vec!["git".into(), "status".into()],
                }],
                extra_dirs: vec![WorkspaceExtraDirDto {
                    canonical_dir: "/tmp/shared-docs".into(),
                    access: PathAccessKind::Read,
                }],
                allowed_tools: vec!["mcp_docs".into()],
            },
        )]),
    };
    assert_eq!(
        serde_json::to_value(&security_policy).unwrap(),
        golden["securityPolicy"]
    );

    let save_policy: SaveSecurityPolicyInput =
        serde_json::from_value(golden["saveSecurityPolicyInput"].clone()).unwrap();
    assert_eq!(save_policy.default_mode, ApprovalMode::ReadOnly);
    assert_eq!(save_policy.protected_paths, vec!["**/.env", "**/*.secret"]);
    assert!(
        serde_json::from_value::<SaveSecurityPolicyInput>(json!({
            "defaultMode": "auto_edit",
            "protectedPaths": ["**/.env"],
            "workspaceTrust": {}
        }))
        .is_err(),
        "SaveSecurityPolicyInput 必须拒绝通过保存接口写入 workspaceTrust"
    );

    let revoke_input: RevokeWorkspaceTrustInput =
        serde_json::from_value(golden["revokeWorkspaceTrustInput"].clone()).unwrap();
    assert_eq!(revoke_input.workspace_key, "/repo/zach-agent");
    assert_eq!(
        revoke_input.target,
        RevokeTrustTargetDto::ExtraDir {
            canonical_dir: "/tmp/shared-docs".into(),
        }
    );
    for (sample, expected) in [
        (RevokeTrustTargetDto::All, json!({ "kind": "all" })),
        (
            RevokeTrustTargetDto::CommandPrefix {
                shell: ShellKind::GitBash,
                prefix: vec!["cargo".into(), "test".into()],
            },
            json!({
                "kind": "command_prefix",
                "shell": "gitBash",
                "prefix": ["cargo", "test"]
            }),
        ),
        (
            RevokeTrustTargetDto::Tool {
                tool_name: "mcp_docs".into(),
            },
            json!({ "kind": "tool", "toolName": "mcp_docs" }),
        ),
    ] {
        assert_eq!(serde_json::to_value(sample).unwrap(), expected);
    }
    assert!(
        serde_json::from_value::<RevokeWorkspaceTrustInput>(json!({
            "workspaceKey": "/repo/zach-agent",
            "target": { "kind": "tool", "tool_name": "mcp_docs" }
        }))
        .is_err(),
        "RevokeTrustTargetDto 字段必须严格使用 camelCase（拒绝 tool_name）"
    );
}

#[test]
fn terminal_shell_dtos_align_with_golden_fixture() {
    let golden = golden_fixture();

    // T-068 A7：TerminalShellsDto / SetTerminalShellInput 黄金契约、camelCase 与 deny_unknown_fields。
    let win_shells = TerminalShellsDto {
        selected: Some(TerminalShellPreferenceDto::GitBash),
        effective: Some(TerminalShellOptionDto {
            id: TerminalShellKindDto::GitBash,
            label: "Git Bash".into(),
            syntax: TerminalShellSyntaxDto::Posix,
            available: true,
            path: Some(r"C:\Program Files\Git\bin\bash.exe".into()),
        }),
        selected_unavailable: false,
        options: vec![
            TerminalShellOptionDto {
                id: TerminalShellKindDto::Pwsh,
                label: "PowerShell 7".into(),
                syntax: TerminalShellSyntaxDto::PowerShell,
                available: true,
                path: Some(r"C:\Program Files\PowerShell\7\pwsh.exe".into()),
            },
            TerminalShellOptionDto {
                id: TerminalShellKindDto::WindowsPowerShell,
                label: "Windows PowerShell 5.1".into(),
                syntax: TerminalShellSyntaxDto::PowerShell,
                available: true,
                path: Some(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into()),
            },
            TerminalShellOptionDto {
                id: TerminalShellKindDto::GitBash,
                label: "Git Bash".into(),
                syntax: TerminalShellSyntaxDto::Posix,
                available: true,
                path: Some(r"C:\Program Files\Git\bin\bash.exe".into()),
            },
        ],
    };
    let win_shells_val = serde_json::to_value(&win_shells).unwrap();
    assert_eq!(
        sorted_keys(&win_shells_val),
        ["effective", "options", "selected", "selectedUnavailable"]
    );
    assert_eq!(win_shells_val, golden["terminalShells"]);

    let unix_fallback = TerminalShellsDto {
        selected: Some(TerminalShellPreferenceDto::Zsh),
        effective: Some(TerminalShellOptionDto {
            id: TerminalShellKindDto::Sh,
            label: "/bin/sh".into(),
            syntax: TerminalShellSyntaxDto::Posix,
            available: true,
            path: Some("/bin/sh".into()),
        }),
        selected_unavailable: true,
        options: vec![
            TerminalShellOptionDto {
                id: TerminalShellKindDto::Bash,
                label: "bash".into(),
                syntax: TerminalShellSyntaxDto::Posix,
                available: true,
                path: Some("/bin/bash".into()),
            },
            TerminalShellOptionDto {
                id: TerminalShellKindDto::Zsh,
                label: "zsh".into(),
                syntax: TerminalShellSyntaxDto::Posix,
                available: false,
                path: None,
            },
        ],
    };
    assert_eq!(
        serde_json::to_value(&unix_fallback).unwrap(),
        golden["terminalShellsUnixFallback"]
    );

    let set_shell: SetTerminalShellInput =
        serde_json::from_value(golden["setTerminalShellInput"].clone()).unwrap();
    assert_eq!(set_shell.shell, Some(TerminalShellPreferenceDto::GitBash));
    let clear_shell: SetTerminalShellInput =
        serde_json::from_value(golden["setTerminalShellClearInput"].clone()).unwrap();
    assert_eq!(clear_shell.shell, None);
    for rejected in [
        json!({ "shell": "sh" }),
        json!({ "shell": "cmd" }),
        json!({ "shell": "gitBash", "extra": true }),
        json!({ "terminalShell": "gitBash" }),
    ] {
        assert!(
            serde_json::from_value::<SetTerminalShellInput>(rejected.clone()).is_err(),
            "SetTerminalShellInput 必须拒绝 sh/cmd 或未知字段：{rejected}"
        );
    }
}

#[test]
fn rewind_dtos_align_with_shared_golden_fixture() {
    let golden = golden_fixture();

    // 1. RewindSessionInput 严格 camelCase + deny_unknown_fields
    let rewind_in: RewindSessionInput =
        serde_json::from_value(golden["rewindSessionInput"].clone())
            .expect("黄金 RewindSessionInput 应反序列化成功");
    assert_eq!(rewind_in.session_id, "sess-golden-1");
    assert_eq!(rewind_in.message_id, "sess-golden-1:msg:0");
    for rejected in [
        json!({ "session_id": "s1", "messageId": "m1" }),
        json!({ "sessionId": "s1", "message_id": "m1" }),
        json!({ "sessionId": "s1", "messageId": "m1", "extra": true }),
    ] {
        assert!(
            serde_json::from_value::<RewindSessionInput>(rejected.clone()).is_err(),
            "RewindSessionInput 必须拒绝非法或未知字段：{rejected}"
        );
    }

    // 2. RewindPreviewDto（正常态省略 blockedReason 与非超限条目的 unrestorableByteLen；阻断态保留 blockedReason）
    let preview = RewindPreviewDto {
        session_id: "sess-golden-1".into(),
        message_id: "sess-golden-1:msg:0".into(),
        target_content: "重做这一步".into(),
        removed_user_turns: 2,
        subsequent_user_turns: 1,
        affected_files: vec![
            RewindAffectedFileDto {
                display_path: "src/main.rs".into(),
                canonical_path: "/repo/app/src/main.rs".into(),
                workspace_root: "/repo/app".into(),
                inside_workspace: true,
                action: RewindFileActionDto::Restore,
                unrestorable_byte_len: None,
            },
            RewindAffectedFileDto {
                display_path: "notes/new.md".into(),
                canonical_path: "/repo/app/notes/new.md".into(),
                workspace_root: "/repo/app".into(),
                inside_workspace: true,
                action: RewindFileActionDto::Delete,
                unrestorable_byte_len: None,
            },
            RewindAffectedFileDto {
                display_path: "/outside/big.bin".into(),
                canonical_path: "/outside/big.bin".into(),
                workspace_root: "/repo/app".into(),
                inside_workspace: false,
                action: RewindFileActionDto::Unrestorable,
                unrestorable_byte_len: Some(3_145_728),
            },
        ],
        has_terminal_exec: true,
        blocked_reason: None,
    };
    let preview_val = serde_json::to_value(&preview).unwrap();
    assert_eq!(preview_val, golden["rewindPreview"]);
    assert_no_json_null(&preview_val, "rewindPreview");

    let blocked_preview = RewindPreviewDto {
        session_id: "sess-golden-1".into(),
        message_id: "sess-golden-1:msg:0".into(),
        target_content: "重做这一步".into(),
        removed_user_turns: 1,
        subsequent_user_turns: 0,
        affected_files: Vec::new(),
        has_terminal_exec: false,
        blocked_reason: Some("历史工作区目录不可用".into()),
    };
    assert_eq!(
        serde_json::to_value(&blocked_preview).unwrap(),
        golden["rewindPreviewBlocked"]
    );

    // 3. RewindSessionResultDto
    let result = RewindSessionResultDto {
        detail: SessionDetailDto {
            session: SessionSummaryDto {
                id: "sess-golden-1".into(),
                title: "重构存储层契约".into(),
                model: Some("claude-sonnet-4-5".into()),
                workspace_root: Some("/repo/app".into()),
                approval_mode: ApprovalMode::AutoEdit,
                created_at_ms: 1_733_100_000_000,
                updated_at_ms: 1_733_100_000_000,
                is_active: false,
                cost_micro_usd: None,
            },
            messages: Vec::new(),
            is_active: false,
            compactions: Vec::new(),
            context_status: None,
            cost_summary: None,
        },
        restored_prompt: "重做这一步".into(),
        restored_file_count: 1,
        deleted_file_count: 1,
        skipped_unrestorable_count: 1,
    };
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        golden["rewindSessionResult"]
    );
}

#[test]
fn user_message_committed_run_finished_and_boundary_timestamp_align_with_golden_fixture() {
    let golden = golden_fixture();

    // UserMessagePersisted -> UserMessageCommitted 与 RunFinished.finishedAtMs 对齐黄金夹具
    let committed = project_agent_event(&AgentEvent::UserMessagePersisted {
        session_id: "s1".into(),
        message_id: "s1:msg:0".into(),
        turn_seq: 0,
        created_at_ms: 1_733_100_010_000,
    })
    .expect("UserMessagePersisted 必须投影为 UserMessageCommitted");
    let committed_env = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 1,
        event: committed,
    };
    assert_eq!(
        serde_json::to_value(&committed_env).unwrap(),
        golden["userMessageCommittedEvent"]
    );

    let finished_env = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 11,
        event: ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            usage: TokenUsageDto {
                input_tokens: 12,
                output_tokens: 34,
                ..TokenUsageDto::default()
            },
            finished_at_ms: 1_733_100_030_000,
            error: None,
        },
    };
    assert_eq!(
        serde_json::to_value(&finished_env).unwrap(),
        golden["runFinishedEvent"]
    );

    // 步间取消显式 TurnOutcomeRecord 的 finished_at_ms 成为助手回合最终时间且不产生多余伪步骤
    let boundary_detail = project_session_detail(
        plain_session(),
        &[
            user_q("s-b:msg:0", 0),
            StoredMessage {
                id: "s-b:msg:1".into(),
                session_id: "s-plain".into(),
                seq: 1,
                message: Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: "第 0 步回复".into(),
                    }],
                },
                created_at_ms: 1_733_500_001_000,
            },
        ],
        &[TraceEntry {
            id: "run-b:step:0".into(),
            session_id: "s-plain".into(),
            run_id: "run-b".into(),
            turn_seq: 0,
            step_index: 0,
            status: TraceStepStatus::Completed,
            error: None,
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 200,
            first_token_ms: Some(50),
            model_duration_ms: Some(150),
            stop_reason: Some(StopReason::ToolUse),
            usage: TokenUsage::default(),
            tool_calls: Vec::new(),
            context_through_seq: None,
            context_hard_truncated: false,
            context_compaction_id: None,
            cost_micro_usd: None,
            created_at_ms: 1_733_500_002_000,
        }],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "run-b".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 1_733_500_009_000,
        }],
        false,
    );
    assert_eq!(boundary_detail.messages.len(), 2);
    assert_eq!(boundary_detail.messages[1].steps.len(), 1);
    assert_eq!(
        boundary_detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_eq!(
        boundary_detail.messages[1].created_at_ms, 1_733_500_009_000,
        "助手回合最终时间必须取显式 TurnOutcomeRecord.finished_at_ms"
    );
}
