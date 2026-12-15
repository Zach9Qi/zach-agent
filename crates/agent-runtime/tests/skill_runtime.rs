//! T-156：`agent-runtime` 运行时技能发现、无工作区/零技能装配、四处指纹一致、显式点名、工具收窄、压缩重注与信任撤权集成测试（A3）。

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use agent_core::{
    ApprovalMode, BoxFuture, CancelToken, CompactionRecord, CompactionRequest, Context,
    ContextInput, CoreError, ModelProvider, PreparedContext, SecretString, Storage,
    compute_context_fingerprint,
};
use agent_runtime::{
    ApprovalDecisionDto, AuthModeDto, ChatRuntime, ChatStreamEvent, CompactSessionInput,
    ContextUsageSourceDto, CustomConnectionDto, EffectivePromptPreviewDto,
    GetEffectivePromptPreviewInput, InMemoryStorage, IpcErrorCode, PromptAssetScopeDto,
    ProtocolKindDto, ProviderPresetIdDto, ResolveApprovalInput, RevokeTrustTargetDto,
    RevokeWorkspaceTrustInput, RewindSessionInput, RunFinishedOutcomeDto, SaveProviderProfileInput,
    SendMessageInput, SessionIdInput, SetActiveModelInput, SetWorkspaceContentTrustInput,
    ToolResultContentDto, WorkspaceContentTrustDto,
};
use context_manager::ContextManagerPlugin;
use serde_json::{Value, json};

use super::common::http_mock::{
    MockReply, RecordedHttp, anthropic_sse_text, anthropic_sse_tool_use, capture_channel,
    spawn_http_server, spawn_sse_server,
};
use super::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::created("skill-runtime", tag, Some("cfg"))
}

struct SkillSpyContext {
    inner: ContextManagerPlugin,
    prepares: Arc<Mutex<Vec<(Vec<String>, Vec<String>, String)>>>,
    compacts: Arc<Mutex<Vec<(Vec<String>, Vec<String>, String)>>>,
}

impl SkillSpyContext {
    fn new() -> Self {
        Self {
            inner: ContextManagerPlugin::default(),
            prepares: Arc::new(Mutex::new(Vec::new())),
            compacts: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl Context for SkillSpyContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let tool_names: Vec<String> = input.tools.iter().map(|t| t.name.clone()).collect();
        let fp = compute_context_fingerprint(input.protocol, input.system.as_ref(), &input.tools);
        self.prepares.lock().expect("prepares 锁中毒").push((
            input.active_skill_ids.clone(),
            tool_names,
            fp,
        ));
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
        self.compacts.lock().expect("compacts 锁中毒").push((
            req.active_skill_ids.clone(),
            tool_names,
            fp,
        ));
        self.inner.compact(req, provider, cancel)
    }
}

fn make_runtime_with_storage(
    tmp: &TempDir,
    storage: Arc<dyn Storage>,
    driver: Arc<MemoryDriver>,
) -> (Arc<ChatRuntime>, Arc<SkillSpyContext>) {
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t156-test",
        driver as Arc<dyn super::common::MockCredDriver>,
    ));
    let spy = Arc::new(SkillSpyContext::new());
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造 ChatRuntime 失败")
            .with_policy_path(tmp.policy_path())
            .with_storage(storage)
            .with_context(Arc::clone(&spy) as Arc<dyn Context>),
    );
    (runtime, spy)
}

fn make_runtime_with_spy(tmp: &TempDir) -> (Arc<ChatRuntime>, Arc<SkillSpyContext>) {
    make_runtime_with_storage(
        tmp,
        Arc::new(InMemoryStorage::default()),
        Arc::new(MemoryDriver::default()),
    )
}

async fn setup_anthropic_profile(runtime: &ChatRuntime, base_url: String, model: &str) {
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-skill".into(),
            name: "Anthropic Skill Mock".into(),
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
            api_key: Some(SecretString::new("sk-ant-skill-key")),
            clear_api_key: false,
            model_overrides: BTreeMap::new(),
        })
        .await
        .expect("保存 Provider 失败");
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "ant-skill".into(),
            model: model.into(),
        })
        .await
        .expect("设置激活模型失败");
}

fn write_skill(root_skills_dir: &std::path::Path, id: &str, skill_md: &str) {
    let dir = root_skills_dir.join(id);
    fs::create_dir_all(&dir).expect("创建技能目录失败");
    fs::write(dir.join("SKILL.md"), skill_md).expect("写入 SKILL.md 失败");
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

fn recorded_system_text(rec: &RecordedHttp) -> String {
    let body: Value = serde_json::from_str(&rec.body).expect("解析请求 JSON 失败");
    body["system"]
        .as_array()
        .expect("Anthropic system 必须为数组")
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[tokio::test]
async fn unbound_workspace_and_zero_skill_tool_assembly_and_fingerprint_parity() {
    let tmp = temp_dir("assembly-fp");
    let cfg = tmp.config_dir();
    fs::create_dir_all(cfg.join("presets")).unwrap();
    fs::write(
        cfg.join("presets").join("narrow-tools.md"),
        "---\nname: 窄工具但允许技能\ndescription: 保留只读文件工具与可用技能\nallowedTools: [\"read\", \"find\"]\n---\n只做只读检查。",
    )
    .unwrap();
    fs::write(
        cfg.join("presets").join("no-skills.md"),
        "---\nname: 禁用技能预设\ndescription: 显式置空 allowedSkills\nallowedSkills: []\n---\n禁用全部技能。",
    )
    .unwrap();

    let (base_url, recorded) = spawn_sse_server(vec![
        anthropic_sse_text("turn-zero-skill"),
        anthropic_sse_text("turn-global-unbound-1"),
        anthropic_sse_text("turn-global-unbound-2"),
        anthropic_sse_text("manual-summary"),
    ])
    .await;
    let (runtime, spy) = make_runtime_with_spy(&tmp);
    setup_anthropic_profile(&runtime, base_url, "claude-sonnet-4-5").await;

    // 1. 零技能且 workspace_root == None：不装配 load_skill / read_skill_resource，zero schema overhead
    let zero_preview = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput::default())
        .await
        .expect("零技能预览失败");
    assert!(zero_preview.skill_index.is_empty());
    assert_eq!(zero_preview.breakdown.skill_index_tokens, 0);
    assert!(
        !zero_preview
            .effective_tools
            .iter()
            .any(|n| n == "load_skill" || n == "read_skill_resource")
    );

    let (sink0, cap0) = capture_channel(Some(Arc::clone(&runtime)));
    let ack0 = runtime
        .send_message(
            SendMessageInput {
                content: "零技能回合".into(),
                ..Default::default()
            },
            sink0,
        )
        .await
        .expect("零技能发送失败");
    let _ = cap0.wait_finished().await;
    let zero_prepare_fp = spy.prepares.lock().unwrap().last().unwrap().2.clone();
    assert_eq!(
        Some(zero_prepare_fp.as_str()),
        zero_preview.context_fingerprint.as_deref()
    );
    let _ = ack0;

    // 2. 挂载全局技能（仍保持 workspace_root == None）：应装配 load_skill / read_skill_resource 且四处指纹一致
    write_skill(
        &cfg.join("skills"),
        "global-helper",
        "---\nname: global-helper\ndescription: Global unbound helper\n---\nGlobal skill body.\n",
    );
    let preview_global = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput::default())
        .await
        .expect("全局技能预览失败");
    assert_eq!(preview_global.skill_index.len(), 1);
    assert_eq!(preview_global.skill_index[0].id, "global-helper");
    assert_eq!(
        preview_global.skill_index[0].scope,
        PromptAssetScopeDto::Global
    );
    assert!(!preview_global.skill_index[0].manual_only);
    assert!(preview_global.breakdown.skill_index_tokens > 0);
    assert!(
        preview_global
            .effective_tools
            .iter()
            .any(|n| n == "load_skill")
    );
    assert!(
        preview_global
            .effective_tools
            .iter()
            .any(|n| n == "read_skill_resource")
    );

    let (sink1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                content: "无工作区全局技能第一轮".into(),
                ..Default::default()
            },
            sink1,
        )
        .await
        .unwrap();
    let _ = cap1.wait_finished().await;
    let prepare_fp_1 = spy.prepares.lock().unwrap().last().unwrap().2.clone();

    let (sink2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "无工作区全局技能第二轮".into(),
                ..Default::default()
            },
            sink2,
        )
        .await
        .unwrap();
    let _ = cap2.wait_finished().await;

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        detail.context_status.unwrap().usage_source,
        ContextUsageSourceDto::Exact,
        "四处指纹一致时 session detail 必须保留 Exact 上下文水位"
    );

    runtime
        .compact_session(CompactSessionInput {
            session_id: ack1.session_id.clone(),
            focus: None,
        })
        .await
        .expect("手动压缩失败");
    let compact_fp = spy.compacts.lock().unwrap().last().unwrap().2.clone();
    assert_eq!(
        Some(prepare_fp_1.as_str()),
        preview_global.context_fingerprint.as_deref()
    );
    assert_eq!(prepare_fp_1, compact_fp);

    // 3. 预设 allowedTools=['read','find'] 保留 load_skill/read_skill_resource；allowedSkills=[] 消除技能工具
    let ws = tmp.workspace("repo");
    let narrow_preview: EffectivePromptPreviewDto = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            preset_id: Some("narrow-tools".into()),
            workspace_root: Some(ws.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        narrow_preview
            .effective_preset
            .as_ref()
            .map(|p| p.id.as_str()),
        Some("narrow-tools")
    );
    assert!(narrow_preview.effective_tools.iter().any(|n| n == "read"));
    assert!(narrow_preview.effective_tools.iter().any(|n| n == "find"));
    assert!(!narrow_preview.effective_tools.iter().any(|n| n == "write"));
    assert!(
        narrow_preview
            .effective_tools
            .iter()
            .any(|n| n == "load_skill")
    );
    assert!(
        narrow_preview
            .effective_tools
            .iter()
            .any(|n| n == "read_skill_resource")
    );

    let no_skills_preview = runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            preset_id: Some("no-skills".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        no_skills_preview
            .effective_preset
            .as_ref()
            .map(|p| p.id.as_str()),
        Some("no-skills")
    );
    assert!(no_skills_preview.skill_index.is_empty());
    assert_eq!(no_skills_preview.breakdown.skill_index_tokens, 0);
    assert!(
        !no_skills_preview
            .effective_tools
            .iter()
            .any(|n| n == "load_skill" || n == "read_skill_resource")
    );

    let reqs = recorded.lock().unwrap();
    assert!(
        !recorded_tool_names(&reqs[0])
            .iter()
            .any(|n| n == "load_skill")
    );
    assert!(
        recorded_tool_names(&reqs[1])
            .iter()
            .any(|n| n == "load_skill")
    );
    assert!(
        recorded_tool_names(&reqs[1])
            .iter()
            .any(|n| n == "read_skill_resource")
    );
}

#[tokio::test]
async fn skill_explicit_invocation_tool_restriction_approval_compaction_rewind_and_trust_revocation()
 {
    let tmp = temp_dir("full-e2e");
    let cfg = tmp.config_dir();
    let ws = tmp.workspace("repo");
    let ext_dir = tmp.subdir("outside");
    let ext_out = ext_dir.join("out.txt");
    fs::write(ws.join("README.md"), "README_LINE\n".repeat(400)).unwrap();

    // 全局 manual_only 技能
    write_skill(
        &cfg.join("skills"),
        "manual-deploy",
        "---\nname: manual-deploy\ndescription: Deploy only on explicit trigger\ndisable-model-invocation: true\n---\nMANUAL_DEPLOY_BODY\n",
    );
    // 工作区受限工具技能（含 zach.yaml restrictedTools: [write] 与 references/guide.txt）
    let ws_skills_dir = ws.join(".agents").join("skills");
    let long_ws_body = format!(
        "---\nname: ws-guard\ndescription: Workspace guarded workflow\n---\nWS_GUARD_HEADER_MARKER\n{}\n",
        "GUIDANCE_DETAIL_LINE ".repeat(350)
    );
    write_skill(&ws_skills_dir, "ws-guard", &long_ws_body);
    fs::write(
        ws_skills_dir.join("ws-guard").join("zach.yaml"),
        "restrictedTools:\n  - write\n",
    )
    .unwrap();
    let ref_dir = ws_skills_dir.join("ws-guard").join("references");
    fs::create_dir_all(&ref_dir).unwrap();
    fs::write(ref_dir.join("guide.txt"), "REF_GUIDE_TOKEN").unwrap();

    let (base_url, recorded) = spawn_sse_server(vec![
        // Turn 1 (无 explicitSkills)：尝试 load_skill("manual-deploy") -> 失败
        anthropic_sse_tool_use("tu-m1", "load_skill", json!({ "name": "manual-deploy" })),
        anthropic_sse_text("t1-after-denied"),
        // Turn 2 (带 explicitSkills=["manual-deploy"])：成功
        anthropic_sse_tool_use("tu-m2", "load_skill", json!({ "name": "manual-deploy" })),
        anthropic_sse_text("t2-manual-ok"),
        // Turn 3 (回退 Turn 2 后)：加载 ws-guard -> 读 guide.txt -> 调 write(触发 ApprovalRequested!) -> 调 read(被 SkillToolRestrictionHook 拦截!)
        anthropic_sse_tool_use("tu-w1", "load_skill", json!({ "name": "ws-guard" })),
        anthropic_sse_tool_use(
            "tu-w2",
            "read_skill_resource",
            json!({ "skill": "ws-guard", "path": "references/guide.txt" }),
        ),
        anthropic_sse_tool_use(
            "tu-w3",
            "write",
            json!({ "path": ext_out.to_string_lossy(), "content": "written via skill" }),
        ),
        anthropic_sse_tool_use("tu-w4", "read", json!({ "path": "README.md" })),
        anthropic_sse_text("t3-done"),
        // Turn 4：凑够 >= 2 kept turns 后手工压缩
        anthropic_sse_text("t4-done"),
        // Manual 压缩摘要调用
        anthropic_sse_text("## 当前目标与约束\n保留工作区受控流程"),
        // Turn 5（重启新建 runtime2）：直接调用 read_skill_resource 无需重新 load_skill，且锚点含 <active_skills>
        anthropic_sse_tool_use(
            "tu-r5",
            "read_skill_resource",
            json!({ "skill": "ws-guard", "path": "references/guide.txt" }),
        ),
        anthropic_sse_text("t5-after-restart-and-compact"),
        // Turn 6（撤销工作区信任后）：不再含 <active_skills>
        anthropic_sse_text("t6-after-revoke"),
    ])
    .await;

    let shared_storage: Arc<dyn Storage> = Arc::new(InMemoryStorage::default());
    let shared_driver = Arc::new(MemoryDriver::default());
    let (runtime, spy) = make_runtime_with_storage(
        &tmp,
        Arc::clone(&shared_storage),
        Arc::clone(&shared_driver),
    );
    setup_anthropic_profile(&runtime, base_url, "claude-sonnet-4-5").await;

    // 校验 explicitSkills 非法字符拦截
    let bad_err = runtime
        .send_message(
            SendMessageInput {
                content: "非法技能名".into(),
                explicit_skills: vec!["bad/skill".into()],
                ..Default::default()
            },
            capture_channel(None).0,
        )
        .await
        .unwrap_err();
    assert_eq!(bad_err.code, IpcErrorCode::InvalidInput);

    // 授予工作区信任（Windows 规范路径防 8.3 短路径错配）
    let trusted_canon = fs::canonicalize(&ws).unwrap_or_else(|_| ws.clone());
    runtime
        .set_workspace_content_trust(SetWorkspaceContentTrustInput {
            workspace_root: trusted_canon.to_string_lossy().into_owned(),
            decision: WorkspaceContentTrustDto::Trusted,
        })
        .await
        .unwrap();

    // Turn 1: ApprovalMode::AutoEdit（带工作区读写与工作区外人工审批），不带 explicitSkills
    let (sink1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                content: "第一轮尝试未点名技能".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: Some(ApprovalMode::AutoEdit),
                ..Default::default()
            },
            sink1,
        )
        .await
        .unwrap();
    let ev1 = cap1.wait_finished().await;
    assert!(ev1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished {
            tool_use_id,
            output,
            ..
        } if tool_use_id == "tu-m1" && output.is_error
    )));
    let session_id = ack1.session_id.clone();

    // Turn 2: 带 explicitSkills=["manual-deploy"] -> SystemPrompt 不变，仅在用户消息 RuntimeContext 中注入并允许加载
    let (sink2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    let _ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(session_id.clone()),
                content: "第二轮显式点名".into(),
                explicit_skills: vec!["manual-deploy".into()],
                ..Default::default()
            },
            sink2,
        )
        .await
        .unwrap();
    let ev2 = cap2.wait_finished().await;
    assert!(ev2.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished {
            tool_use_id,
            output,
            ..
        } if tool_use_id == "tu-m2" && !output.is_error
    )));

    // 验证 Rewind 会清掉 Turn 2 激活的 manual-deploy，之后新轮 initial_active_skill_ids 为空
    let detail_before_rewind = runtime
        .get_session_detail(SessionIdInput {
            session_id: session_id.clone(),
        })
        .await
        .unwrap();
    let turn2_msg_id = detail_before_rewind
        .messages
        .iter()
        .find(|m| m.content.contains("第二轮显式点名"))
        .expect("Turn 2 用户消息存在")
        .id
        .clone();
    runtime
        .rewind_session(RewindSessionInput {
            session_id: session_id.clone(),
            message_id: turn2_msg_id,
        })
        .await
        .expect("回退 Turn 2 失败");

    // Turn 3: 加载 ws-guard -> 读 guide.txt -> 调 write(触发审批且保留策略审批!) -> 调 read(被收窄 Hook 拒绝!)
    let prepares_before_t3 = spy.prepares.lock().unwrap().len();
    let (sink3, cap3) = capture_channel(Some(Arc::clone(&runtime)));
    let ack3 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(session_id.clone()),
                content: "第三轮工作区受控技能".into(),
                ..Default::default()
            },
            sink3,
        )
        .await
        .unwrap();
    let approval_ev = cap3.wait_for_approval(1).await;
    let approval_tool_id = match &approval_ev.event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            tool_name,
            ..
        } => {
            assert_eq!(tool_use_id, "tu-w3");
            assert_eq!(tool_name, "write");
            tool_use_id.clone()
        }
        other => panic!("预期 write 仍触发策略审批，实际: {other:?}"),
    };
    assert!(
        runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: session_id.clone(),
                run_id: ack3.run_id.clone(),
                tool_use_id: approval_tool_id,
                decision: ApprovalDecisionDto::ApproveOnce,
            })
            .await
            .unwrap()
            .resolved
    );
    let ev3 = cap3.wait_finished().await;
    let finished_tool = |id: &str| {
        ev3.iter()
            .find_map(|e| match &e.event {
                ChatStreamEvent::ToolCallFinished {
                    tool_use_id,
                    output,
                    ..
                } if tool_use_id == id => Some(output),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing ToolCallFinished for {id}"))
    };
    assert!(!finished_tool("tu-w1").is_error);
    let ref_out = finished_tool("tu-w2");
    assert!(!ref_out.is_error);
    assert!(matches!(
        ref_out.content.first(),
        Some(ToolResultContentDto::Text { text }) if text.contains("REF_GUIDE_TOKEN")
    ));
    assert!(!finished_tool("tu-w3").is_error);
    assert!(finished_tool("tu-w4").is_error);
    assert!(ev3.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    )));
    assert!(ext_out.is_file());
    // 回退已清除 manual-deploy，Turn 3 初始活跃技能应为空
    assert!(
        spy.prepares.lock().unwrap()[prepares_before_t3]
            .0
            .is_empty()
    );

    // Turn 4 后执行 Manual 压缩 -> 验证 active_skill_ids=['ws-guard'] 落盘且 Turn 5 锚点消息携带 <active_skills>
    let (sink4, cap4) = capture_channel(Some(Arc::clone(&runtime)));
    let _ = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(session_id.clone()),
                content: "第四轮续写".into(),
                ..Default::default()
            },
            sink4,
        )
        .await
        .unwrap();
    let _ = cap4.wait_finished().await;

    let compact_res = runtime
        .compact_session(CompactSessionInput {
            session_id: session_id.clone(),
            focus: None,
        })
        .await
        .unwrap();
    assert!(compact_res.compaction.is_some());
    assert_eq!(
        spy.compacts.lock().unwrap().last().unwrap().0,
        vec!["ws-guard".to_owned()]
    );

    // 重建新 ChatRuntime 实例模拟应用重启（共享持久化 storage），直接调用 read_skill_resource 无需重新 load_skill
    let (restarted_runtime, _restarted_spy) =
        make_runtime_with_storage(&tmp, Arc::clone(&shared_storage), shared_driver);
    let (sink5, cap5) = capture_channel(Some(Arc::clone(&restarted_runtime)));
    let _ = restarted_runtime
        .send_message(
            SendMessageInput {
                session_id: Some(session_id.clone()),
                content: "第五轮重启与压缩后校验".into(),
                ..Default::default()
            },
            sink5,
        )
        .await
        .unwrap();
    let ev5 = cap5.wait_finished().await;
    let restarted_res_ok = ev5.iter().any(|e| {
        matches!(
            &e.event,
            ChatStreamEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == "tu-r5"
                && !output.is_error
                && matches!(
                    output.content.first(),
                    Some(ToolResultContentDto::Text { text }) if text.contains("REF_GUIDE_TOKEN")
                )
        )
    });
    assert!(
        restarted_res_ok,
        "重启并压缩后应无需重新 load_skill 即可读资源"
    );

    // 撤销工作区信任后，预览与后续轮次立即失效工作区技能，也不再重注 ws-guard
    let preview_before_revoke = restarted_runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(session_id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        preview_before_revoke
            .skill_index
            .iter()
            .any(|s| s.id == "ws-guard")
    );
    restarted_runtime
        .revoke_workspace_trust(RevokeWorkspaceTrustInput {
            workspace_key: preview_before_revoke
                .workspace_root
                .clone()
                .expect("规范工作区路径"),
            target: RevokeTrustTargetDto::ContentTrust,
        })
        .await
        .unwrap();
    let preview_after_revoke = restarted_runtime
        .get_effective_prompt_preview(GetEffectivePromptPreviewInput {
            session_id: Some(session_id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        !preview_after_revoke
            .skill_index
            .iter()
            .any(|s| s.id == "ws-guard")
    );

    let (sink6, cap6) = capture_channel(Some(Arc::clone(&restarted_runtime)));
    let _ = restarted_runtime
        .send_message(
            SendMessageInput {
                session_id: Some(session_id.clone()),
                content: "第六轮撤权后".into(),
                ..Default::default()
            },
            sink6,
        )
        .await
        .unwrap();
    let _ = cap6.wait_finished().await;

    let reqs = recorded.lock().unwrap();
    // req 0..=1: Turn 1; req 2..=3: Turn 2; req 4..=8: Turn 3; req 9: Turn 4; req 10: Compact; req 11..=12: Turn 5; req 13: Turn 6
    let turn1_sys = recorded_system_text(&reqs[0]);
    let turn2_sys = recorded_system_text(&reqs[2]);
    assert_eq!(
        turn2_sys, turn1_sys,
        "显式点名技能不得改写 SystemPrompt 前缀，以保持跨轮前缀缓存命中"
    );
    assert!(turn2_sys.contains("manual-deploy"));
    let turn2_json: Value = serde_json::from_str(&reqs[2].body).expect("解析 Turn 2 请求失败");
    let turn2_user_msg = turn2_json["messages"]
        .as_array()
        .and_then(|msgs| msgs.last())
        .expect("Turn 2 末尾应为用户消息");
    assert!(
        turn2_user_msg
            .to_string()
            .contains("Explicit Skills Requested: manual-deploy"),
        "Turn 2 用户消息应附带显式点名技能 RuntimeContext：{turn2_user_msg}"
    );
    assert_eq!(
        recorded_system_text(&reqs[4]),
        recorded_system_text(&reqs[5]),
        "Turn 3 调用 load_skill 后同轮后续步 SystemPrompt 必须与第 0 步字节一致"
    );
    assert_eq!(
        recorded_system_text(&reqs[4]),
        recorded_system_text(&reqs[8])
    );
    let turn5_body = &reqs[11].body;
    assert!(turn5_body.contains("<conversation_summary"));
    assert!(turn5_body.contains("<active_skills>"));
    assert!(turn5_body.contains("WS_GUARD_HEADER_MARKER"));
    let turn6_body = &reqs[13].body;
    assert!(!turn6_body.contains("<active_skills>"));
    assert!(!turn6_body.contains("WS_GUARD_HEADER_MARKER"));
}

#[tokio::test]
async fn resume_session_restores_manual_only_explicit_skill_and_ignores_deleted_ones() {
    let tmp = temp_dir("resume-explicit-skill");
    let skills_dir = tmp.config_dir().join("skills");
    write_skill(
        &skills_dir,
        "manual-deploy",
        "---\nname: manual-deploy\ndescription: Manual deploy skill\n---\nMANUAL_DEPLOY_RESUME_BODY\n",
    );
    fs::write(
        skills_dir.join("manual-deploy").join("zach.yaml"),
        "invocation: manual_only\n",
    )
    .unwrap();
    write_skill(
        &skills_dir,
        "manual-removed",
        "---\nname: manual-removed\ndescription: Removed before resume\n---\nREMOVED_BODY\n",
    );
    fs::write(
        skills_dir.join("manual-removed").join("zach.yaml"),
        "invocation: manual_only\n",
    )
    .unwrap();

    let (base_url, _recorded) = spawn_http_server(vec![
        // 首轮第 0 步在调用 load_skill 前失败（不可重试 400）
        MockReply::Error {
            status: 400,
            body: r#"{"error":{"type":"invalid_request_error","message":"step0 failed"}}"#.into(),
        },
        // 续跑后依次调用保留的 manual-deploy 与已被删除的 manual-removed，再完成回合
        MockReply::sse(anthropic_sse_tool_use(
            "tu_load_kept",
            "load_skill",
            json!({ "name": "manual-deploy" }),
        )),
        MockReply::sse(anthropic_sse_tool_use(
            "tu_load_gone",
            "load_skill",
            json!({ "name": "manual-removed" }),
        )),
        MockReply::sse(anthropic_sse_text("续跑加载显式技能完成")),
    ])
    .await;
    let (runtime, _spy) = make_runtime_with_spy(&tmp);
    setup_anthropic_profile(&runtime, base_url, "claude-sonnet-4-5").await;

    let (sink1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                content: "执行手工部署".into(),
                explicit_skills: vec!["manual-deploy".into(), "manual-removed".into()],
                ..Default::default()
            },
            sink1,
        )
        .await
        .expect("首轮发起失败");
    let envs1 = cap1.wait_finished().await;
    assert!(matches!(
        envs1.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            ..
        }
    ));

    // 续跑前删除其中一个原显式点名技能，续跑不得整体报错，并应仅保留仍有效的 manual-deploy 授权
    fs::remove_dir_all(skills_dir.join("manual-removed")).unwrap();

    let (sink2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .resume_session(&ack1.session_id, sink2)
        .await
        .expect("删除部分显式技能后续跑仍应成功启动");
    let envs2 = cap2.wait_finished().await;
    assert!(matches!(
        envs2.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));

    let kept_output = envs2
        .iter()
        .find_map(|env| match &env.event {
            ChatStreamEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == "tu_load_kept" => Some(output),
            _ => None,
        })
        .expect("应收到 manual-deploy 的 load_skill 结果");
    assert!(
        !kept_output.is_error,
        "续跑必须恢复 manual_only 显式技能授权：{kept_output:?}"
    );
    assert!(kept_output.content.iter().any(|c| matches!(
        c,
        ToolResultContentDto::Text { text } if text.contains("MANUAL_DEPLOY_RESUME_BODY")
    )));

    let gone_output = envs2
        .iter()
        .find_map(|env| match &env.event {
            ChatStreamEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == "tu_load_gone" => Some(output),
            _ => None,
        })
        .expect("应收到 manual-removed 的 load_skill 结果");
    assert!(gone_output.is_error, "已删除技能不得继续被加载");
}
