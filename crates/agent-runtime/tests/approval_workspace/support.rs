use std::sync::Arc;

use agent_core::{
    BoxFuture, CoreError, SecretString, SessionRecord, Storage, StoredMessage, Tool, TraceEntry,
};
use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, AuthModeDto, BuiltinToolDefaultsDto,
    BuiltinToolPolicyActionDto, ChatRuntime, ChatStreamEvent, CustomConnectionDto,
    DEFAULT_DENIED_PATH_PATTERNS, InMemoryStorage, ProtocolKindDto, ProviderPresetIdDto,
    ResolveApprovalInput, SaveProviderProfileInput, SaveSecurityPolicyInput,
};
use approval_policy::PolicyRule;
use tokio::sync::Notify;
use tool_terminal::ShellProbe;

use crate::common::http_mock::CapturedStream;
use crate::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

pub const TEST_PROFILE_NAME: &str = "Anthropic";
pub const TEST_MODEL: &str = "claude-sonnet-4-5";

pub fn temp_dir(tag: &str) -> TempDir {
    TempDir::created("t023", tag, Some("cfg"))
}

pub async fn save_anthropic_profile(
    runtime: &ChatRuntime,
    profile_id: &str,
    base_url: String,
    api_key: &str,
) {
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: profile_id.into(),
            name: TEST_PROFILE_NAME.into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec![TEST_MODEL.into()],
            api_key: Some(SecretString::new(api_key)),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some(TEST_MODEL.into()),
            model_context_windows: Default::default(),
        })
        .await
        .expect("保存测试连接配置失败");
}

pub async fn make_configured_runtime(
    tmp: &TempDir,
    base_url: String,
    storage: Option<Arc<dyn Storage>>,
    extra_rules: Vec<PolicyRule>,
) -> Arc<ChatRuntime> {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t023-test",
        driver,
    ));
    let mut rt = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_policy_rules(extra_rules);
    if let Some(s) = storage {
        rt = rt.with_storage(s);
    }
    let rt = Arc::new(rt);
    save_anthropic_profile(&rt, "mock-anthropic", base_url, "sk-ant-t023-test-key-0001").await;
    rt
}

pub async fn make_runtime_with_shell_probe(
    tmp: &TempDir,
    service: &str,
    profile_id: &str,
    base_url: String,
    api_key: &str,
    probe: Arc<dyn ShellProbe>,
) -> Arc<ChatRuntime> {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(service, driver));
    let rt = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造 ChatRuntime 失败")
            .with_shell_probe(probe),
    );
    save_anthropic_profile(&rt, profile_id, base_url, api_key).await;
    rt
}

pub async fn make_runtime_with_extra_tools(
    tmp: &TempDir,
    base_url: String,
    tools: Vec<Arc<dyn Tool>>,
) -> Arc<ChatRuntime> {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t047-extra-tools",
        driver,
    ));
    let rt = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造 ChatRuntime 失败")
            .with_tools(tools),
    );
    save_anthropic_profile(
        &rt,
        "mock-anthropic-t047",
        base_url,
        "sk-ant-t047-test-key-0001",
    )
    .await;
    rt
}

pub async fn configure_ask_for_mutating_tools(runtime: &ChatRuntime) {
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                read: BuiltinToolPolicyActionDto::Allow,
                find: BuiltinToolPolicyActionDto::Allow,
                grep: BuiltinToolPolicyActionDto::Allow,
                write: BuiltinToolPolicyActionDto::Ask,
                edit: BuiltinToolPolicyActionDto::Ask,
                exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            custom_rules: Vec::new(),
            denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
        })
        .await
        .expect("配置 ask 测试策略失败");
}

pub fn resolve_approval(
    runtime: &ChatRuntime,
    session_id: &str,
    run_id: &str,
    tool_use_id: &str,
    decision: ApprovalDecisionDto,
    reason: Option<&str>,
) -> bool {
    runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: session_id.to_owned(),
            run_id: run_id.to_owned(),
            tool_use_id: tool_use_id.to_owned(),
            decision,
            reason: reason.map(str::to_owned),
        })
        .expect("提交审批决议失败")
        .resolved
}

pub async fn assert_and_resolve_approvals(
    runtime: &ChatRuntime,
    stream: &CapturedStream,
    session_id: &str,
    run_id: &str,
    expected: &[(&str, ApprovalRiskLevelDto, ApprovalDecisionDto)],
) {
    for (idx, (expected_id, expected_risk, decision)) in expected.iter().enumerate() {
        let ev = stream.wait_for_approval(idx + 1).await;
        match &ev.event {
            ChatStreamEvent::ApprovalRequested {
                tool_use_id,
                risk_level,
                ..
            } => {
                assert_eq!(
                    tool_use_id,
                    expected_id,
                    "第 {} 张审批卡 tool_use_id 不符",
                    idx + 1
                );
                assert_eq!(risk_level, expected_risk, "工具 {expected_id} 风险等级不符");
            }
            other => panic!("预期 approval_requested，实际：{other:?}"),
        }
        assert!(resolve_approval(
            runtime,
            session_id,
            run_id,
            expected_id,
            *decision,
            None,
        ));
    }
}

pub struct GatedWorkspaceStorage {
    pub inner: InMemoryStorage,
    pub entered: Arc<Notify>,
    pub release: Arc<Notify>,
}

impl Storage for GatedWorkspaceStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        self.inner.create_session(session)
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.get_session(session_id)
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        self.inner.list_sessions()
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_messages(session_id, messages)
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        self.inner.load_messages(session_id)
    }

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_traces(session_id, entries)
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        self.inner.load_traces(session_id)
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.rename_session(session_id, title)
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        let inner = self.inner.clone();
        let sid = session_id.to_owned();
        let ws = workspace_root.map(str::to_owned);
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            inner.update_session_workspace(&sid, ws.as_deref()).await
        })
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        self.inner.delete_session(session_id)
    }

    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a agent_core::TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.record_turn_outcome(record)
    }

    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::TurnOutcomeRecord>, CoreError>> {
        self.inner.load_turn_outcomes(session_id)
    }

    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_file_snapshots(session_id, snapshots)
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<agent_core::FileSnapshotRecord>, CoreError>> {
        self.inner
            .load_file_snapshots_from(session_id, from_turn_seq)
    }

    fn append_compaction<'a>(
        &'a self,
        record: &'a agent_core::CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_compaction(record)
    }

    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::CompactionRecord>, CoreError>> {
        self.inner.load_compactions(session_id)
    }

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        self.inner
            .rewind_session_to(session_id, from_seq, from_turn_seq)
    }
}
