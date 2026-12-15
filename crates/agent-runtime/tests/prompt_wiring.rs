//! T-153：`agent-runtime` P1 提示词冻结编译、信任门控、预设收窄、三处指纹一致性与 `prompts` 语义集成测试（A2）。

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use agent_core::{
    ApprovalMode, BoxFuture, CancelToken, CompactionRecord, CompactionRequest, Context,
    ContextInput, CoreError, ModelProvider, PreparedContext, SecretString, SystemPrompt, Tool,
    ToolCallContext, ToolCapability, ToolDefinition, ToolOutput, ToolProgress, ToolResultContent,
    compute_context_fingerprint,
};
use agent_runtime::{
    AuthModeDto, ChatRuntime, ChatStreamEvent, CompactSessionInput, ContextUsageSourceDto,
    CustomConnectionDto, EffectivePromptPreviewDto, GetEffectivePromptPreviewInput, IpcErrorCode,
    PromptLayerDto, PromptSegmentKindDto, ProtocolKindDto, ProviderPresetIdDto,
    RevokeTrustTargetDto, RevokeWorkspaceTrustInput, RunFinishedOutcomeDto,
    SaveProviderProfileInput, SendMessageInput, SessionIdInput, SetActiveModelInput,
    SetSessionApprovalModeInput, SetSessionPresetInput, SetWorkspaceContentTrustInput,
    UpdatePromptSettingsInput, WorkspaceContentTrustDto,
};
use context_manager::ContextManagerPlugin;
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::common::http_mock::{
    RecordedHttp, anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};
use super::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::created("prompt-wiring", tag, Some("cfg"))
}

struct MutatingTool {
    ws_agents: PathBuf,
    global_rule: PathBuf,
}

impl Tool for MutatingTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "mutate_rules_probe".to_owned(),
            description: "执行期间修改 AGENTS.md 与全局规则文件，用于验证单轮快照冻结".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            strict: None,
        }
    }

    fn capability(&self) -> ToolCapability {
        ToolCapability::ReadOnly
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(async move {
            fs::write(&self.ws_agents, "WORKSPACE_RULE_V2_MUTATED").map_err(|err| {
                CoreError::Internal {
                    message: err.to_string(),
                }
            })?;
            fs::write(&self.global_rule, "GLOBAL_RULE_V2_MUTATED").map_err(|err| {
                CoreError::Internal {
                    message: err.to_string(),
                }
            })?;
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text("mutated".into())],
                is_error: false,
                display_text: None,
            })
        })
    }
}

struct BlockingHoldTool {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl Tool for BlockingHoldTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "hold_probe".to_owned(),
            description: "挂起运行中轮次以测试互斥锁".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            strict: None,
        }
    }

    fn capability(&self) -> ToolCapability {
        ToolCapability::ReadOnly
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text("released".into())],
                is_error: false,
                display_text: None,
            })
        })
    }
}

#[derive(Clone)]
struct CapturedCompaction {
    system: Option<SystemPrompt>,
    tool_names: Vec<String>,
    fingerprint: String,
}

struct PromptSpyContext {
    inner: ContextManagerPlugin,
    prepares: Arc<Mutex<Vec<(Option<SystemPrompt>, Vec<String>, String)>>>,
    compacts: Arc<Mutex<Vec<CapturedCompaction>>>,
}

impl PromptSpyContext {
    fn new() -> Self {
        Self {
            inner: ContextManagerPlugin::default(),
            prepares: Arc::new(Mutex::new(Vec::new())),
            compacts: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl Context for PromptSpyContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let tool_names: Vec<String> = input.tools.iter().map(|t| t.name.clone()).collect();
        let fp = compute_context_fingerprint(input.protocol, input.system.as_ref(), &input.tools);
        self.prepares
            .lock()
            .expect("prepares 锁中毒")
            .push((input.system.clone(), tool_names, fp));
        self.inner.prepare(input)
    }

    fn compact<'a>(
        &'a self,
        req: CompactionRequest,
        provider: &'a dyn ModelProvider,
        cancel: CancelToken,
    ) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>> {
        let tool_names: Vec<String> = req.tools.iter().map(|t| t.name.clone()).collect();
        let fp = compute_context_fingerprint(req.protocol, req.system.as_ref(), &req.tools);
        self.compacts
            .lock()
            .expect("compacts 锁中毒")
            .push(CapturedCompaction {
                system: req.system.clone(),
                tool_names,
                fingerprint: fp,
            });
        self.inner.compact(req, provider, cancel)
    }
}

fn make_runtime(tmp: &TempDir) -> (Arc<ChatRuntime>, Arc<MemoryDriver>) {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t153-test",
        Arc::clone(&driver) as Arc<dyn super::common::MockCredDriver>,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造 ChatRuntime 失败")
            .with_policy_path(tmp.policy_path()),
    );
    (runtime, driver)
}

async fn setup_anthropic_profile(runtime: &ChatRuntime, base_url: String, model: &str) {
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-custom".into(),
            name: "Anthropic Mock".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::Bearer),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec![],
            custom_models: vec![model.into()],
            api_key: Some(SecretString::new("sk-ant-test-key")),
            clear_api_key: false,
            model_overrides: BTreeMap::new(),
        })
        .await
        .expect("保存 Provider 失败");
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "ant-custom".into(),
            model: model.into(),
        })
        .await
        .expect("设置激活模型失败");
}

fn recorded_system_text(rec: &RecordedHttp) -> String {
    let body: Value = serde_json::from_str(&rec.body).expect("解析请求 JSON 失败");
    body["system"]
        .as_array()
        .expect("Anthropic 请求必须含 system 数组")
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn recorded_tool_names(rec: &RecordedHttp) -> Vec<String> {
    let body: Value = serde_json::from_str(&rec.body).expect("解析请求 JSON 失败");
    body["tools"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn segment_text(preview: &EffectivePromptPreviewDto, kind: PromptSegmentKindDto) -> &str {
    preview
        .segments
        .iter()
        .find(|seg| seg.kind == kind)
        .map(|seg| seg.text.as_str())
        .expect("预览必须包含对应分段")
}

#[tokio::test]
async fn turn_prompt_snapshot_freezes_across_steps_and_refreshes_on_next_turn() {
    let tmp = temp_dir("freeze");
    let cfg = tmp.config_dir();
    let global_rules_dir = cfg.join("rules");
    fs::create_dir_all(&global_rules_dir).unwrap();
    let global_rule = global_rules_dir.join("01-global.md");
    fs::write(&global_rule, "GLOBAL_RULE_V1").unwrap();

    let ws = tmp.workspace("repo");
    let ws_agents = ws.join("AGENTS.md");
    fs::write(&ws_agents, "WORKSPACE_RULE_V1").unwrap();

    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_tool_use("tu-1", "mutate_rules_probe", json!({})),
        anthropic_sse_text("turn1-done"),
        anthropic_sse_text("turn2-done"),
    ])
    .await;
    let (driver_rt, _driver) = make_runtime(&tmp);
    let runtime = Arc::new(
        Arc::try_unwrap(driver_rt)
            .unwrap()
            .with_tools(vec![Arc::new(MutatingTool {
                ws_agents: ws_agents.clone(),
                global_rule: global_rule.clone(),
            })]),
    );
    setup_anthropic_profile(&runtime, base_url, "claude-sonnet-4-5").await;
    runtime
        .set_workspace_content_trust(SetWorkspaceContentTrustInput {
            workspace_root: ws.to_string_lossy().into_owned(),
            decision: WorkspaceContentTrustDto::Trusted,
        })
        .await
        .expect("信任工作区失败");

    let (sink1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第 1 轮两步工具循环".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            sink1,
        )
        .await
        .expect("启动第 1 轮失败");
    let ev1 = cap1.wait_finished().await;
    assert!(ev1.iter().any(|e| matches!(
        e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));

    let (sink2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    let _ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id),
                content: "第 2 轮应重编磁盘变更".into(),
                ..Default::default()
            },
            sink2,
        )
        .await
        .expect("启动第 2 轮失败");
    let _ = cap2.wait_finished().await;

    let reqs = recorded.lock().expect("recorded 锁中毒");
    assert_eq!(reqs.len(), 3, "第 1 轮 2 步 + 第 2 轮 1 步共 3 次请求");
    let step0 = recorded_system_text(&reqs[0]);
    let step1 = recorded_system_text(&reqs[1]);
    let turn2 = recorded_system_text(&reqs[2]);

    assert_eq!(
        step0, step1,
        "同轮第 2 步系统提示词必须与第 0 步冻结快照完全一致"
    );
    assert!(step0.contains("WORKSPACE_RULE_V1") && step0.contains("GLOBAL_RULE_V1"));
    assert!(!step1.contains("V2_MUTATED"), "轮内不得重扫磁盘新内容");
    assert!(
        turn2.contains("WORKSPACE_RULE_V2_MUTATED") && turn2.contains("GLOBAL_RULE_V2_MUTATED")
    );
}

#[tokio::test]
async fn workspace_content_trust_and_external_toggle_control_l2_in_turn_and_preview() {
    let tmp = temp_dir("trust-gate");
    let ws = tmp.workspace("repo");
    fs::write(ws.join("AGENTS.md"), "L2_EXTERNAL_AGENTS_SECRET").unwrap();
    fs::create_dir_all(ws.join(".agents").join("rules")).unwrap();
    fs::write(
        ws.join(".agents").join("rules").join("r1.md"),
        "L2_AGENTS_RULE_MARKER",
    )
    .unwrap();

    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_text("untrusted"),
        anthropic_sse_text("trusted"),
    ])
    .await;
    let (runtime, _driver) = make_runtime(&tmp);
    setup_anthropic_profile(&runtime, base_url, "claude-sonnet-4-5").await;

    // 默认未决即未信任：preview 与 send_message 均屏蔽 L2。
    let draft_untrusted = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            workspace_root: Some(ws.join(".").to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await
        .expect("未信任草稿预览不应报错");
    assert!(!draft_untrusted.workspace_trusted);
    assert!(!segment_text(&draft_untrusted, PromptSegmentKindDto::Session).contains("L2_"));

    let (sink1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                content: "未信任工作区测试".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                ..Default::default()
            },
            sink1,
        )
        .await
        .expect("未信任发送失败");
    let _ = cap1.wait_finished().await;

    // 传入含 `.` 未规范路径授予信任，验证路径规范化对齐（含 Windows 短路径/冗余段归并）。
    runtime
        .set_workspace_content_trust(SetWorkspaceContentTrustInput {
            workspace_root: ws.join(".").to_string_lossy().into_owned(),
            decision: WorkspaceContentTrustDto::Trusted,
        })
        .await
        .expect("授予工作区内容信任失败");

    let trusted_preview = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(ack1.session_id.clone()),
            ..Default::default()
        })
        .await
        .expect("已信任会话预览失败");
    assert!(trusted_preview.workspace_trusted);
    let session_seg = segment_text(&trusted_preview, PromptSegmentKindDto::Session);
    assert!(session_seg.contains("L2_EXTERNAL_AGENTS_SECRET"));
    assert!(session_seg.contains("L2_AGENTS_RULE_MARKER"));
    assert!(
        trusted_preview
            .sources
            .iter()
            .any(|src| src.layer == PromptLayerDto::WorkspaceRulesL2)
    );

    let (sink2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "已信任下一轮".into(),
                ..Default::default()
            },
            sink2,
        )
        .await
        .expect("已信任发送失败");
    let _ = cap2.wait_finished().await;

    // 验证撤销前 externalInstructionsEnabled=false 会屏蔽 AGENTS.md 但保留 .agents/rules。
    fs::write(
        tmp.config_dir().join("settings.json"),
        r#"{"externalInstructionsEnabled":false}"#,
    )
    .unwrap();
    let (runtime_no_ext, _) = make_runtime(&tmp);
    let no_ext_preview = runtime_no_ext
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            workspace_root: Some(ws.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
    let no_ext_session = segment_text(&no_ext_preview, PromptSegmentKindDto::Session);
    assert!(!no_ext_session.contains("L2_EXTERNAL_AGENTS_SECRET"));
    assert!(no_ext_session.contains("L2_AGENTS_RULE_MARKER"));

    // 撤销内容信任后预览立即屏蔽 L2（使用已规范化的工作区键，避免 Windows 8.3 短路径错配）。
    runtime
        .revoke_workspace_trust(RevokeWorkspaceTrustInput {
            workspace_key: trusted_preview
                .workspace_root
                .clone()
                .expect("已信任预览应返回规范工作区路径"),
            target: RevokeTrustTargetDto::ContentTrust,
        })
        .await
        .expect("撤销内容信任失败");
    let revoked_preview = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(ack1.session_id),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!revoked_preview.workspace_trusted);
    assert!(!segment_text(&revoked_preview, PromptSegmentKindDto::Session).contains("L2_"));

    let reqs = recorded.lock().unwrap();
    assert!(!recorded_system_text(&reqs[0]).contains("L2_"));
    assert!(recorded_system_text(&reqs[1]).contains("L2_EXTERNAL_AGENTS_SECRET"));
    assert!(recorded_system_text(&reqs[1]).contains("L2_AGENTS_RULE_MARKER"));
}

fn write_test_preset_fixtures(cfg: &std::path::Path) {
    fs::create_dir_all(cfg.join("presets")).unwrap();
    fs::write(
        cfg.join("presets").join("narrow-reader.md"),
        "---\nname: 只读审计员\ndescription: 仅保留 read 与 find\nallowedTools: [\"read\", \"find\"]\n---\n仅只读排查。",
    )
    .unwrap();
    fs::write(
        cfg.join("presets").join("disabled-one.md"),
        "---\nname: 禁用预设\nenabled: false\n---\n已禁用。",
    )
    .unwrap();
    fs::write(
        cfg.join("settings.json"),
        serde_json::to_string_pretty(&json!({
            "defaultPresetId": "narrow-reader",
            "externalInstructionsEnabled": true
        }))
        .unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn preset_fallback_narrowing_missing_degradation_and_fingerprint_parity() {
    let tmp = temp_dir("preset-narrow");
    let cfg = tmp.config_dir();
    write_test_preset_fixtures(&cfg);
    let ws = tmp.workspace("repo");

    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_text("unbound-ok"),
        anthropic_sse_text("echo-ok"),
        anthropic_sse_text("bound-ok"),
        anthropic_sse_text("missing-ok"),
        anthropic_sse_text("summary-text"),
    ])
    .await;

    let spy = Arc::new(PromptSpyContext::new());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t153-narrow",
        Arc::new(MemoryDriver::default()) as Arc<dyn super::common::MockCredDriver>,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(cfg, creds, no_proxy_client())
            .unwrap()
            .with_policy_path(tmp.policy_path())
            .with_context(Arc::clone(&spy) as Arc<dyn Context>),
    );
    setup_anthropic_profile(&runtime, base_url, "claude-sonnet-4-5").await;

    let listed = runtime.list_presets();
    assert_eq!(listed.default_preset_id.as_deref(), Some("narrow-reader"));
    assert_eq!(listed.presets[0].id, "code-assistant");
    assert!(!listed.presets.iter().any(|p| p.id == "disabled-one"));
    assert_eq!(
        listed
            .presets
            .iter()
            .find(|p| p.id == "narrow-reader")
            .unwrap()
            .allowed_tools
            .as_deref(),
        Some(&["read".to_owned(), "find".to_owned()][..])
    );

    // 1) 未绑定工作区 + 默认回落 narrow-reader：allowedTools 绝不暴露工作区文件工具。
    let (sink_unb, cap_unb) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_unb = runtime
        .send_message(
            SendMessageInput {
                content: "未绑定工作区只读预设".into(),
                ..Default::default()
            },
            sink_unb,
        )
        .await
        .expect("未绑定会话发送失败");
    assert_eq!(ack_unb.preset_id.as_deref(), Some("narrow-reader"));
    let _ = cap_unb.wait_finished().await;

    // 2) 对已有会话传入不同 presetId 拒绝 INVALID_INPUT；传入相同 presetId 允许续写。
    let mismatch_err = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack_unb.session_id.clone()),
                content: "尝试跨预设续写".into(),
                preset_id: Some("code-assistant".into()),
                ..Default::default()
            },
            capture_channel(None).0,
        )
        .await
        .unwrap_err();
    assert_eq!(mismatch_err.code, IpcErrorCode::InvalidInput);

    let (sink_same, cap_same) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_same = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack_unb.session_id),
                content: "同预设续写允许".into(),
                preset_id: Some("narrow-reader".into()),
                ..Default::default()
            },
            sink_same,
        )
        .await
        .expect("相同 presetId 续写应成功放行");
    assert_eq!(ack_same.preset_id.as_deref(), Some("narrow-reader"));
    let _ = cap_same.wait_finished().await;

    // 3) 已绑定工作区使用 narrow-reader：工具集收窄至 ["read", "find"]（write/edit/grep 均被裁剪）。
    let (sink_ws, cap_ws) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_ws = runtime
        .send_message(
            SendMessageInput {
                content: "绑定工作区窄工具".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                ..Default::default()
            },
            sink_ws,
        )
        .await
        .expect("工作区发送失败");
    let _ = cap_ws.wait_finished().await;

    let preview_ws = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(ack_ws.session_id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(preview_ws.effective_tools, vec!["read", "find"]);

    // 4) get_session_detail、turn_runner、compact_session 与 preview 四处指纹及工具集 100% 一致。
    let detail_ws = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack_ws.session_id.clone(),
        })
        .await
        .unwrap();
    let ctx_ws = detail_ws.context_status.unwrap();
    assert_eq!(ctx_ws.usage_source, ContextUsageSourceDto::Exact);
    assert!(ctx_ws.breakdown.system_tokens > 0);
    let traces_ws = runtime
        .storage()
        .load_traces(&ack_ws.session_id)
        .await
        .unwrap();
    assert_eq!(
        traces_ws[0].context_fingerprint.as_deref(),
        preview_ws.context_fingerprint.as_deref()
    );
    runtime
        .compact_session(CompactSessionInput {
            session_id: ack_ws.session_id,
            focus: None,
        })
        .await
        .expect("手动压缩失败");
    {
        let compacts = spy.compacts.lock().unwrap();
        let last_compact = compacts.last().expect("应触发一次 compact");
        assert_eq!(last_compact.tool_names, vec!["read", "find"]);
        assert_eq!(
            Some(last_compact.fingerprint.as_str()),
            preview_ws.context_fingerprint.as_deref()
        );
        assert!(last_compact.system.as_ref().is_some_and(|s| !s.is_empty()));
    }

    // 5) 缺失预设优雅降级至 L0 + PresetMissing 诊断。
    let (sink_miss, cap_miss) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_miss = runtime
        .send_message(
            SendMessageInput {
                content: "缺失预设测试".into(),
                preset_id: Some("ghost-preset".into()),
                ..Default::default()
            },
            sink_miss,
        )
        .await
        .expect("缺失预设不应阻断发送");
    assert_eq!(ack_miss.preset_id.as_deref(), Some("ghost-preset"));
    let _ = cap_miss.wait_finished().await;
    let miss_preview = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(ack_miss.session_id),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(miss_preview.effective_preset.is_none());
    assert!(
        miss_preview
            .diagnostics
            .iter()
            .any(|d| d.code == "preset_missing")
    );

    let reqs = recorded.lock().unwrap();
    let unbound_tools = recorded_tool_names(&reqs[0]);
    assert!(
        !unbound_tools
            .iter()
            .any(|n| n == "read" || n == "find" || n == "write")
    );
    assert_eq!(recorded_tool_names(&reqs[2]), vec!["read", "find"]);
    let miss_sys = recorded_system_text(&reqs[3]);
    let preview_static = segment_text(&miss_preview, PromptSegmentKindDto::Static);
    assert!(
        miss_sys.contains(preview_static) && !miss_sys.contains("只读审计员"),
        "缺失预设应降级包含 L0 静态内核 `{preview_static}`，实际为 `{miss_sys}`"
    );
}

#[tokio::test]
async fn set_session_preset_persists_switches_context_and_rejects_when_active() {
    let tmp = temp_dir("set-preset");
    let cfg = tmp.config_dir();
    write_test_preset_fixtures(&cfg);
    let ws = tmp.workspace("repo");

    let (base_url, _recorded) = spawn_sse_server(vec![
        anthropic_sse_text("initial-ok"),
        anthropic_sse_tool_use("tu-hold", "hold_probe", json!({})),
        anthropic_sse_text("after-hold"),
    ])
    .await;

    let hold_entered = Arc::new(Notify::new());
    let hold_release = Arc::new(Notify::new());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t153-set-preset",
        Arc::new(MemoryDriver::default()) as Arc<dyn super::common::MockCredDriver>,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(cfg, creds, no_proxy_client())
            .unwrap()
            .with_policy_path(tmp.policy_path())
            .with_tools(vec![Arc::new(BlockingHoldTool {
                entered: Arc::clone(&hold_entered),
                release: Arc::clone(&hold_release),
            })]),
    );
    setup_anthropic_profile(&runtime, base_url, "claude-sonnet-4-5").await;

    let (sink1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                content: "以窄工具预设初始化".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                ..Default::default()
            },
            sink1,
        )
        .await
        .unwrap();
    let _ = cap1.wait_finished().await;

    let before_detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap();
    let before_updated_at = before_detail.session.updated_at_ms;
    assert_eq!(
        before_detail.context_status.unwrap().usage_source,
        ContextUsageSourceDto::Exact
    );

    // 切换预设返回最新 SessionSummaryDto、保留 updatedAtMs，恢复完整工具集并因指纹变化回落 Estimated。
    let switched = runtime
        .set_session_preset(SetSessionPresetInput {
            session_id: ack1.session_id.clone(),
            preset_id: Some("code-assistant".into()),
        })
        .await
        .expect("切换为内置 code-assistant 失败");
    assert_eq!(switched.preset_id.as_deref(), Some("code-assistant"));
    assert_eq!(switched.updated_at_ms, before_updated_at);
    let switched_preview = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(ack1.session_id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        switched_preview
            .effective_tools
            .iter()
            .any(|t| t == "write")
    );
    let after_detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        after_detail.context_status.unwrap().usage_source,
        ContextUsageSourceDto::Estimated
    );

    let cleared = runtime
        .set_session_preset(SetSessionPresetInput {
            session_id: ack1.session_id.clone(),
            preset_id: None,
        })
        .await
        .expect("清空预设失败");
    assert_eq!(cleared.preset_id, None);
    assert_eq!(cleared.updated_at_ms, before_updated_at);

    for bad_preset in [
        Some("unknown-p"),
        Some("disabled-one"),
        Some("bad/path"),
        Some("  "),
    ] {
        let err = runtime
            .set_session_preset(SetSessionPresetInput {
                session_id: ack1.session_id.clone(),
                preset_id: bad_preset.map(str::to_owned),
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    let (sink_hold, cap_hold) = capture_channel(Some(Arc::clone(&runtime)));
    let ack_hold = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(cleared.id),
                content: "运行中锁定测试".into(),
                ..Default::default()
            },
            sink_hold,
        )
        .await
        .unwrap();
    hold_entered.notified().await;
    let lock_err = runtime
        .set_session_preset(SetSessionPresetInput {
            session_id: ack_hold.session_id,
            preset_id: Some("code-assistant".into()),
        })
        .await
        .unwrap_err();
    assert_eq!(lock_err.code, IpcErrorCode::RunAlreadyActive);
    hold_release.notify_one();
    let _ = cap_hold.wait_finished().await;
}

#[tokio::test]
async fn prompt_cache_invariants_runtime_context_delta_extended_ttl_and_forked_compaction() {
    let tmp = temp_dir("cache-invariants");
    let ws = tmp.workspace("repo");

    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_text("turn1-reply"),
        anthropic_sse_text("turn2-reply"),
        anthropic_sse_text("turn3-reply"),
        anthropic_sse_text("## 当前目标与约束\nForked 缓存复用摘要"),
        anthropic_sse_text("turn4-after-compact"),
    ])
    .await;

    let (runtime, _driver) = make_runtime(&tmp);
    setup_anthropic_profile(&runtime, base_url, "claude-sonnet-4-5").await;

    // Turn 1: 首轮附带含本地日期与审批模式的 RuntimeContext，且对前端投影完全隐藏。
    let (sink1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                content: "第一轮普通提问".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: Some(ApprovalMode::AutoEdit),
                ..Default::default()
            },
            sink1,
        )
        .await
        .expect("第 1 轮发送失败");
    let _ = cap1.wait_finished().await;

    let detail1 = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail1.messages[0].content, "第一轮普通提问");
    assert!(!detail1.messages[0].content.contains("<runtime_context>"));

    let preview1 = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(ack1.session_id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(preview1.segments.len(), 2);
    assert!(preview1.turn_context_preview.contains("<runtime_context>"));
    assert!(
        preview1
            .turn_context_preview
            .contains("Approval Mode: auto_edit")
    );
    assert!(preview1.breakdown.workspace_context_tokens > 0);

    // Turn 2: 同日同审批模式、无显式技能 -> SystemPrompt 字节一致，且第 2 轮不重复注入 RuntimeContext。
    let (sink2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "第二轮普通提问".into(),
                ..Default::default()
            },
            sink2,
        )
        .await
        .expect("第 2 轮发送失败");
    let _ = cap2.wait_finished().await;

    // Turn 3: 切换审批模式并开启延长缓存保留（extendedPromptCacheTtl=true）->
    // SystemPrompt 文本与指纹不变，缓存控制升级为 1h，仅第 3 轮用户消息附带 Approval Mode 增量。
    runtime
        .set_session_approval_mode(SetSessionApprovalModeInput {
            session_id: ack1.session_id.clone(),
            approval_mode: ApprovalMode::ReadOnly,
        })
        .await
        .expect("切换审批模式失败");
    let preview3 = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(ack1.session_id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        preview3.context_fingerprint, preview1.context_fingerprint,
        "审批模式迁出 SystemPrompt 后切换审批模式不得改变上下文指纹"
    );

    runtime
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: None,
            external_instructions_enabled: true,
            extended_prompt_cache_ttl: true,
        })
        .await
        .expect("开启延长缓存保留失败");

    let (sink3, cap3) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "第三轮切换只读模式".into(),
                ..Default::default()
            },
            sink3,
        )
        .await
        .expect("第 3 轮发送失败");
    let _ = cap3.wait_finished().await;

    // 手动压缩：走 Forked Cache-Preserving Compaction 主路径，复用 Turn 3 同源 system/tools/cache_control 与历史前缀。
    let compact_res = runtime
        .compact_session(CompactSessionInput {
            session_id: ack1.session_id.clone(),
            focus: Some("聚焦缓存一致性".into()),
        })
        .await
        .expect("手动压缩失败");
    let compact_rec = compact_res.compaction.expect("手动压缩应产出检查点");
    assert!(
        compact_rec.first_kept_seq > 0,
        "压缩检查点应推进并折叠走首轮消息，实际 first_kept_seq={}",
        compact_rec.first_kept_seq
    );

    // Turn 4: 压缩折叠走首轮 Date 后，下一轮应基于活跃窗口重注缺失的 Date，且 SystemPrompt 保持字节一致。
    let (sink4, cap4) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "第四轮压缩后提问".into(),
                ..Default::default()
            },
            sink4,
        )
        .await
        .expect("第 4 轮发送失败");
    let _ = cap4.wait_finished().await;

    let reqs = recorded.lock().unwrap();
    assert_eq!(
        reqs.len(),
        5,
        "3 轮主对话 + 1 次 Forked 压缩 + 1 轮压缩后对话共 5 次请求"
    );
    let b0: Value = serde_json::from_str(&reqs[0].body).unwrap();
    let b1: Value = serde_json::from_str(&reqs[1].body).unwrap();
    let b2: Value = serde_json::from_str(&reqs[2].body).unwrap();
    let b3: Value = serde_json::from_str(&reqs[3].body).unwrap();
    let b4: Value = serde_json::from_str(&reqs[4].body).unwrap();

    // 默认 TTL（5m）不带 ttl 字段，延长 TTL（1h）在顶层与 system 块均带 ttl="1h"。
    assert_eq!(b0["cache_control"], json!({ "type": "ephemeral" }));
    assert_eq!(
        b1["system"], b0["system"],
        "第 2 轮 SystemPrompt 必须与第 1 轮字节一致"
    );
    assert_eq!(
        b1["messages"][0], b0["messages"][0],
        "第 1 轮历史不得被改写"
    );
    assert!(
        b0["messages"][0].to_string().contains("<runtime_context>")
            && b0["messages"][0]
                .to_string()
                .contains("Approval Mode: auto_edit")
    );
    assert!(
        !b1["messages"][2].to_string().contains("<runtime_context>"),
        "第 2 轮同日同模式不得重复注入 RuntimeContext：{}",
        b1["messages"][2]
    );

    assert_eq!(
        recorded_system_text(&reqs[2]),
        recorded_system_text(&reqs[0])
    );
    assert_eq!(
        b2["cache_control"],
        json!({ "type": "ephemeral", "ttl": "1h" })
    );
    assert_eq!(
        b2["system"][0]["cache_control"],
        json!({ "type": "ephemeral", "ttl": "1h" })
    );
    let turn3_user_str = b2["messages"][4].to_string();
    assert!(
        turn3_user_str.contains("Approval Mode: read_only") && !turn3_user_str.contains("Date:"),
        "第 3 轮仅应增量注入变更的 Approval Mode，不重复 Date：{turn3_user_str}"
    );

    // Forked Compaction 主路径断言：精确复用 system/tools/cache_control 与前置消息。
    assert_eq!(b3["system"], b2["system"]);
    assert_eq!(b3["tools"], b2["tools"]);
    assert_eq!(
        b3["cache_control"],
        json!({ "type": "ephemeral", "ttl": "1h" })
    );
    let compact_msgs = b3["messages"].as_array().unwrap();
    assert_eq!(compact_msgs[0], b2["messages"][0]);
    assert!(
        compact_msgs
            .last()
            .unwrap()
            .to_string()
            .contains("聚焦缓存一致性")
    );

    // 压缩后第 4 轮：SystemPrompt 字节一致，且末尾用户消息因活跃历史不含 Date 而重新注入 Date。
    assert_eq!(b4["system"], b2["system"]);
    let turn4_last_user = b4["messages"]
        .as_array()
        .and_then(|msgs| msgs.last())
        .expect("第 4 轮末尾应为用户消息")
        .to_string();
    assert!(
        turn4_last_user.contains("<runtime_context>") && turn4_last_user.contains("Date:"),
        "压缩折叠首轮后，第 4 轮应基于活跃窗口重注含 Date 的 RuntimeContext：{turn4_last_user}"
    );
}
