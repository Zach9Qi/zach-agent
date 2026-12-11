//! 将 `tool-fs`（`OutsidePolicy::AllowViaApprovalGate`）、`ApprovalPolicyEngine`（`Hook`）
//! 与 `ApprovalBroker`（`ApprovalHandler`）挂载到 `AgentRuntime` 的端到端闭环集成测试。
//!
//! 覆盖：
//! 1. 工作区内只读工具自动放行；硬拒绝路径（空串、`\0`、驱动器相对、UNC、设备路径、`.env`）无条件拦截且不触及审批代理；
//!    悬空软链即便越过审批也会被工具层纵深防御拦截；
//! 2. 合法工作区外路径触发 `RequireApproval(High)`，经 `ApprovalBroker::resolve(..., Approve)` 后成功写入与读取；
//! 3. 合法工作区外路径在 `ApprovalBroker::resolve(..., Deny)` 后跳过执行且磁盘文件保持原样；
//! 4. 等待审批或工具执行期间触发 `CancelSource::cancel()` 立即返回 `RunOutcome::Cancelled` 并清理审批槽位。

use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::pin::Pin;
#[cfg(windows)]
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use agent_core::{
    AgentEvent, AgentRuntime, ApprovalBroker, ApprovalDecision, BoxFuture, CancelSource,
    CancelToken, ContentBlock, CoreError, Message, ModelProvider, ModelRequest, ModelStream,
    ModelStreamEvent, PartialUsage, ProtocolKind, RiskLevel, Role, RunOutcome, StopReason,
    StreamBlockDelta, StreamBlockKind, TurnRequest,
};
use approval_policy::{
    ApprovalPolicyEngine, PathToolSpec, PolicyConfig, PolicyEffect, PolicyRule, RuleMatcher,
    WorkspaceBoundary,
};
use futures_core::Stream;
use serde_json::{Value, json};
use tempfile::TempDir;
use tool_fs::{
    FsSandboxConfig, OutsidePolicy, TOOL_EDIT, TOOL_FIND, TOOL_GREP, TOOL_READ, TOOL_WRITE,
    builtin_fs_tools,
};

fn fs_path_tool_specs() -> Vec<PathToolSpec> {
    vec![
        PathToolSpec::required(TOOL_READ, ["path"]),
        PathToolSpec::required(TOOL_WRITE, ["path"]),
        PathToolSpec::required(TOOL_EDIT, ["path"]),
        PathToolSpec::required(TOOL_GREP, ["path"]),
        PathToolSpec::required(TOOL_FIND, ["path"]),
    ]
}

struct VecModelStream {
    events: VecDeque<Result<ModelStreamEvent, CoreError>>,
}

impl Stream for VecModelStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.events.pop_front())
    }
}

struct ScriptedProvider {
    turns: Mutex<VecDeque<Vec<Result<ModelStreamEvent, CoreError>>>>,
}

impl ScriptedProvider {
    fn new(turns: Vec<Vec<Result<ModelStreamEvent, CoreError>>>) -> Arc<Self> {
        Arc::new(Self {
            turns: Mutex::new(turns.into()),
        })
    }
}

impl ModelProvider for ScriptedProvider {
    fn id(&self) -> &str {
        "scripted-fs-mock"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        _request: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        let events = self
            .turns
            .lock()
            .expect("turns lock")
            .pop_front()
            .expect("脚本响应步数不足");
        let stream: ModelStream = Box::pin(VecModelStream {
            events: events.into(),
        });
        Box::pin(std::future::ready(Ok(stream)))
    }
}

fn tool_use_turn(
    tool_use_id: &str,
    tool_name: &str,
    arguments: &Value,
) -> Vec<Result<ModelStreamEvent, CoreError>> {
    vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some(format!("resp_{tool_use_id}")),
            model: Some("mock-model".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(10),
                output_tokens: Some(5),
                ..Default::default()
            }),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::ToolUse {
                id: tool_use_id.into(),
                name: tool_name.into(),
            },
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson(arguments.to_string()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ]
}

fn final_text_turn(text: &str) -> Vec<Result<ModelStreamEvent, CoreError>> {
    vec![
        Ok(ModelStreamEvent::MessageStart {
            response_id: Some("resp_final".into()),
            model: Some("mock-model".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(15),
                output_tokens: Some(6),
                ..Default::default()
            }),
        }),
        Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        }),
        Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text(text.into()),
        }),
        Ok(ModelStreamEvent::BlockStop { index: 0 }),
        Ok(ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
        }),
        Ok(ModelStreamEvent::MessageStop),
    ]
}

fn user_message(text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::Text { text: text.into() }],
    }
}

fn default_denied_patterns() -> Vec<String> {
    [
        "**/.env",
        "**/.env.*",
        "**/secrets/**",
        "secrets/**",
        "**/*.pem",
        "**/*.key",
    ]
    .into_iter()
    .map(ToOwned::to_owned)
    .collect()
}

fn build_runtime(
    workspace: &Path,
    provider: Arc<dyn ModelProvider>,
    broker: Arc<ApprovalBroker>,
) -> AgentRuntime {
    let denied = default_denied_patterns();
    let mut policy_config = PolicyConfig::new(workspace);
    for spec in fs_path_tool_specs() {
        policy_config = policy_config.with_path_tool(spec);
    }
    for pat in &denied {
        policy_config = policy_config.with_denied_path_pattern(pat.clone());
    }
    // 默认基线：仅工作区内 read / find / grep 自动放行
    policy_config = policy_config
        .with_rule(PolicyRule {
            id: "allow-inside-read".into(),
            effect: PolicyEffect::Allow,
            matcher: RuleMatcher {
                tool_name: Some(TOOL_READ.into()),
                workspace_boundary: WorkspaceBoundary::InsideWorkspace,
                path_pattern: None,
                command_pattern: None,
            },
            reason: "工作区内读取自动放行".into(),
        })
        .with_rule(PolicyRule {
            id: "allow-inside-find".into(),
            effect: PolicyEffect::Allow,
            matcher: RuleMatcher {
                tool_name: Some(TOOL_FIND.into()),
                workspace_boundary: WorkspaceBoundary::InsideWorkspace,
                path_pattern: None,
                command_pattern: None,
            },
            reason: "工作区内目录查找自动放行".into(),
        })
        .with_rule(PolicyRule {
            id: "allow-inside-grep".into(),
            effect: PolicyEffect::Allow,
            matcher: RuleMatcher {
                tool_name: Some(TOOL_GREP.into()),
                workspace_boundary: WorkspaceBoundary::InsideWorkspace,
                path_pattern: None,
                command_pattern: None,
            },
            reason: "工作区内文本搜索自动放行".into(),
        });

    let engine = Arc::new(ApprovalPolicyEngine::new(policy_config).expect("初始化策略引擎失败"));
    let tools = builtin_fs_tools(
        FsSandboxConfig::new(workspace)
            .with_denied_path_patterns(denied)
            .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate),
    )
    .expect("初始化文件沙箱工具失败");

    AgentRuntime::new(provider)
        .with_tools(tools)
        .with_hooks(vec![engine])
        .with_approval_handler(broker)
}

fn create_dangling_link(link_path: &Path, scratch_parent: &Path) {
    #[cfg(unix)]
    {
        let nonexistent = scratch_parent.join("never_existed_target");
        std::os::unix::fs::symlink(&nonexistent, link_path).expect("Unix 创建悬空符号链接应成功");
    }
    #[cfg(windows)]
    {
        let transient_target = scratch_parent.join("transient_junction_target");
        fs::create_dir_all(&transient_target).expect("创建临时联接目标目录应成功");
        match std::os::windows::fs::symlink_dir(&transient_target, link_path) {
            Ok(()) => {}
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied
                    || err.raw_os_error() == Some(1314) =>
            {
                let status = Command::new("cmd")
                    .args([
                        "/C",
                        "mklink",
                        "/J",
                        &link_path.to_string_lossy(),
                        &transient_target.to_string_lossy(),
                    ])
                    .status()
                    .expect("调用 cmd mklink /J 应成功");
                assert!(status.success(), "mklink /J 应成功");
            }
            Err(err) => panic!("创建 Windows 悬空符号链接失败: {err}"),
        }
        fs::remove_dir(&transient_target).expect("删除联接目标制造悬空重解析点应成功");
    }
}

async fn wait_for_pending(broker: &ApprovalBroker, tool_use_id: &str) {
    for _ in 0..200 {
        if broker.is_pending(tool_use_id) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("等待审批请求 `{tool_use_id}` 挂起超时");
}

#[tokio::test]
async fn runtime_auto_allows_workspace_read_and_hard_denies_bypass_broker() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let scratch = base.path().join("scratch");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&scratch).expect("创建 scratch 失败");
    fs::write(workspace.join("readme.md"), "hello-sandbox\n").expect("写入 readme 失败");
    fs::write(workspace.join(".env"), "SECRET=top").expect("写入 .env 失败");
    create_dangling_link(&workspace.join("dangling"), &scratch);

    let provider = ScriptedProvider::new(vec![
        tool_use_turn("call_read_ok", TOOL_READ, &json!({ "path": "readme.md" })),
        tool_use_turn("call_deny_empty", TOOL_READ, &json!({ "path": "" })),
        tool_use_turn("call_deny_nul", TOOL_READ, &json!({ "path": "a\0b.txt" })),
        tool_use_turn(
            "call_deny_drive",
            TOOL_READ,
            &json!({ "path": "C:rel.txt" }),
        ),
        tool_use_turn(
            "call_deny_unc",
            TOOL_READ,
            &json!({ "path": r"\\server\share\x" }),
        ),
        tool_use_turn(
            "call_deny_dev",
            TOOL_READ,
            &json!({ "path": r"\\.\PhysicalDrive0" }),
        ),
        tool_use_turn("call_deny_env", TOOL_READ, &json!({ "path": ".env" })),
        tool_use_turn(
            "call_dangling",
            TOOL_WRITE,
            &json!({ "path": "dangling/new.txt", "content": "should-fail" }),
        ),
        final_text_turn("done"),
    ]);

    let broker = Arc::new(ApprovalBroker::new());
    let runtime = build_runtime(&workspace, provider, Arc::clone(&broker));

    // 悬空链接触发高风险审批；即便人工误点 Approve，工具层纵深防御也必须拒绝执行
    let broker_bg = Arc::clone(&broker);
    let approver = tokio::spawn(async move {
        wait_for_pending(&broker_bg, "call_dangling").await;
        let pending = broker_bg.pending_requests();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].tool_use_id, "call_dangling");
        assert_eq!(pending[0].risk_level, RiskLevel::High);
        assert!(broker_bg.resolve("call_dangling", ApprovalDecision::Approve));
    });

    let mut events = Vec::new();
    let result = runtime
        .run_turn_with_sink(
            TurnRequest::new("sess_hard_deny", "mock-model", vec![user_message("run")]),
            CancelToken::default(),
            |ev| events.push(ev.clone()),
        )
        .await
        .expect("运行时不应报错");
    approver.await.expect("后台审批任务异常");

    assert_eq!(result.outcome, RunOutcome::Completed);

    // 确认 6 项硬拒绝均未触发任何 ApprovalRequested 事件
    let requested_ids: Vec<String> = events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::ApprovalRequested { request } => Some(request.tool_use_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(requested_ids, vec!["call_dangling".to_owned()]);

    // 验证 call_read_ok 成功，6 项硬拒绝与 call_dangling 均为 is_error: true
    let finished: Vec<(String, bool, String)> = events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } => {
                let text = output
                    .content
                    .iter()
                    .filter_map(|c| match c {
                        agent_core::ToolResultContent::Text(t) => Some(t.as_str()),
                        agent_core::ToolResultContent::Image(_) => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Some((tool_use_id.clone(), output.is_error, text))
            }
            _ => None,
        })
        .collect();

    let read_ok = finished
        .iter()
        .find(|(id, _, _)| id == "call_read_ok")
        .expect("缺少 call_read_ok");
    assert!(!read_ok.1);
    assert!(read_ok.2.contains("1| hello-sandbox"));

    for id in [
        "call_deny_empty",
        "call_deny_nul",
        "call_deny_drive",
        "call_deny_unc",
        "call_deny_dev",
        "call_deny_env",
        "call_dangling",
    ] {
        let entry = finished
            .iter()
            .find(|(tid, _, _)| tid == id)
            .unwrap_or_else(|| panic!("缺少工具结束事件 `{id}`"));
        assert!(entry.1, "工具 `{id}` 必须返回 is_error: true");
    }
}

#[tokio::test]
async fn runtime_outside_workspace_write_and_read_succeed_after_broker_approve() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let outside = base.path().join("outside");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&outside).expect("创建 outside 失败");

    let provider = ScriptedProvider::new(vec![
        tool_use_turn(
            "call_out_write",
            TOOL_WRITE,
            &json!({ "path": "../outside/approved.txt", "content": "approved-body\n" }),
        ),
        tool_use_turn(
            "call_out_read",
            TOOL_READ,
            &json!({ "path": "../outside/approved.txt" }),
        ),
        final_text_turn("outside-ok"),
    ]);

    let broker = Arc::new(ApprovalBroker::new());
    let runtime = build_runtime(&workspace, provider, Arc::clone(&broker));

    let broker_bg = Arc::clone(&broker);
    let approver = tokio::spawn(async move {
        for expected_id in ["call_out_write", "call_out_read"] {
            wait_for_pending(&broker_bg, expected_id).await;
            let req = broker_bg
                .pending_requests()
                .into_iter()
                .find(|r| r.tool_use_id == expected_id)
                .expect("应存在对应待审批请求");
            assert_eq!(req.risk_level, RiskLevel::High);
            assert!(broker_bg.resolve(expected_id, ApprovalDecision::Approve));
        }
    });

    let mut events = Vec::new();
    let result = runtime
        .run_turn_with_sink(
            TurnRequest::new("sess_approve", "mock-model", vec![user_message("outside")]),
            CancelToken::default(),
            |ev| events.push(ev.clone()),
        )
        .await
        .expect("运行时不应报错");
    approver.await.expect("审批协程异常");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(
        fs::read_to_string(outside.join("approved.txt")).expect("读取区外已批文件失败"),
        "approved-body\n"
    );

    let read_result = events
        .iter()
        .find_map(|ev| match ev {
            AgentEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == "call_out_read" => Some(output.clone()),
            _ => None,
        })
        .expect("缺少 call_out_read 结束事件");
    assert!(!read_result.is_error);
    let text = match read_result.content.first() {
        Some(agent_core::ToolResultContent::Text(t)) => t.as_str(),
        _ => "",
    };
    assert!(text.contains("1| approved-body"));
}

#[tokio::test]
async fn runtime_outside_workspace_write_and_edit_skipped_after_broker_deny() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let outside = base.path().join("outside");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&outside).expect("创建 outside 失败");
    let protected = outside.join("protected.txt");
    fs::write(&protected, "original-content\n").expect("写入保护文件失败");

    let provider = ScriptedProvider::new(vec![
        tool_use_turn(
            "call_deny_write",
            TOOL_WRITE,
            &json!({ "path": "../outside/protected.txt", "content": "overwritten" }),
        ),
        tool_use_turn(
            "call_deny_edit",
            TOOL_EDIT,
            &json!({
                "path": "../outside/protected.txt",
                "edits": [{ "old": "original", "new": "mutated" }]
            }),
        ),
        final_text_turn("denied-safely"),
    ]);

    let broker = Arc::new(ApprovalBroker::new());
    let runtime = build_runtime(&workspace, provider, Arc::clone(&broker));

    let broker_bg = Arc::clone(&broker);
    let denier = tokio::spawn(async move {
        for expected_id in ["call_deny_write", "call_deny_edit"] {
            wait_for_pending(&broker_bg, expected_id).await;
            assert!(broker_bg.resolve(
                expected_id,
                ApprovalDecision::Deny {
                    reason: "用户拒绝修改区外文件".into(),
                },
            ));
        }
    });

    let mut events = Vec::new();
    let result = runtime
        .run_turn_with_sink(
            TurnRequest::new("sess_deny", "mock-model", vec![user_message("deny")]),
            CancelToken::default(),
            |ev| events.push(ev.clone()),
        )
        .await
        .expect("运行时不应报错");
    denier.await.expect("拒绝协程异常");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(
        fs::read_to_string(&protected).expect("读取保护文件失败"),
        "original-content\n",
        "审批拒绝后区外文件绝不能被修改"
    );

    for expected_id in ["call_deny_write", "call_deny_edit"] {
        let finished = events
            .iter()
            .find_map(|ev| match ev {
                AgentEvent::ToolCallFinished {
                    tool_use_id,
                    output,
                    duration_ms,
                    ..
                } if tool_use_id == expected_id => Some((output.is_error, *duration_ms)),
                _ => None,
            })
            .expect("缺少 ToolCallFinished 事件");
        assert!(finished.0, "拒绝审批的工具结果应为 is_error: true");
        assert_eq!(finished.1, 0, "未实际执行的工具耗时应为 0");
    }
}

#[tokio::test]
async fn runtime_cancellation_during_approval_and_tool_execution_returns_cancelled() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let outside = base.path().join("outside");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&outside).expect("创建 outside 失败");

    // 1. 审批挂起期间取消：立即返回 Cancelled、清理槽位且不写文件
    let provider = ScriptedProvider::new(vec![tool_use_turn(
        "call_cancel_approval",
        TOOL_WRITE,
        &json!({ "path": "../outside/never_written.txt", "content": "nope" }),
    )]);
    let broker = Arc::new(ApprovalBroker::new());
    let runtime = build_runtime(&workspace, provider, Arc::clone(&broker));

    let cancel_source = CancelSource::new();
    let cancel_bg = cancel_source.clone();
    let broker_bg = Arc::clone(&broker);
    let canceller = tokio::spawn(async move {
        wait_for_pending(&broker_bg, "call_cancel_approval").await;
        cancel_bg.cancel();
    });

    let result = runtime
        .run_turn(
            TurnRequest::new(
                "sess_cancel_wait",
                "mock-model",
                vec![user_message("cancel")],
            ),
            cancel_source.token(),
        )
        .await
        .expect("取消应返回 Ok(RunResult { Cancelled })");
    canceller.await.expect("取消协程异常");

    assert_eq!(result.outcome, RunOutcome::Cancelled);
    assert!(
        broker.pending_requests().is_empty(),
        "取消后审批等待槽位必须全部清空"
    );
    assert!(!outside.join("never_written.txt").exists());

    // 2. 工具调用开始后立即触发取消：确认进入 ToolCallStarted 后工具被中断，返回 RunOutcome::Cancelled
    let big_file = workspace.join("big_for_cancel.txt");
    fs::write(&big_file, "line-for-cancel-test\n".repeat(100_000)).expect("写入大文件失败");
    let exec_cancel = CancelSource::new();
    let exec_cancel_trigger = exec_cancel.clone();
    let provider2 = ScriptedProvider::new(vec![tool_use_turn(
        "call_cancel_exec",
        TOOL_READ,
        &json!({ "path": "big_for_cancel.txt" }),
    )]);
    let runtime2 = build_runtime(&workspace, provider2, Arc::new(ApprovalBroker::new()));
    let mut exec_events = Vec::new();
    let res2 = runtime2
        .run_turn_with_sink(
            TurnRequest::new(
                "sess_cancel_exec",
                "mock-model",
                vec![user_message("read-big")],
            ),
            exec_cancel.token(),
            |ev| {
                exec_events.push(ev.clone());
                if matches!(
                    ev,
                    AgentEvent::ToolCallStarted { tool_use_id, .. } if tool_use_id == "call_cancel_exec"
                ) {
                    exec_cancel_trigger.cancel();
                }
            },
        )
        .await
        .expect("执行中取消应返回 Ok(RunResult { Cancelled })");
    assert_eq!(res2.outcome, RunOutcome::Cancelled);
    assert!(
        exec_events
            .iter()
            .any(|ev| matches!(ev, AgentEvent::ToolCallStarted { tool_use_id, .. } if tool_use_id == "call_cancel_exec")),
        "应已进入 ToolCallStarted 阶段再被取消"
    );
    assert!(
        !exec_events
            .iter()
            .any(|ev| matches!(ev, AgentEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == "call_cancel_exec")),
        "被取消的工具不得发出 ToolCallFinished"
    );
}
