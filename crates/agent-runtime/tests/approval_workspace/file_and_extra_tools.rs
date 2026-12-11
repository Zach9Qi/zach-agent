use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::{
    BoxFuture, CancelToken, CoreError, SessionAlwaysScope, Tool, ToolCallContext, ToolDefinition,
    ToolOutput, ToolPolicyMetadata, ToolProgress, ToolResultContent,
};
use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, ChatStreamEvent, IpcErrorCode, ResolveApprovalInput,
    SendMessageInput, SessionIdInput, SetSessionWorkspaceInput,
};
use serde_json::json;

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};

use super::support::{
    configure_ask_for_mutating_tools, make_configured_runtime, make_runtime_with_extra_tools,
    resolve_approval, temp_dir,
};

#[tokio::test]
async fn file_policy_enforces_auto_allow_denied_env_outside_high_risk_and_session_always() {
    let tmp = temp_dir("file-policy-turn1");
    let ws1 = tmp.subdir("ws1");
    let outside_file = tmp.path.join("outside.txt");
    fs::write(&outside_file, "OUTSIDE_CONTENT").expect("写入越界测试文件失败");
    fs::write(ws1.join("README.md"), "HELLO_WS1").expect("写入 README 失败");
    fs::write(ws1.join(".env"), "API_SECRET=topsecret").expect("写入 .env 失败");

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use("t1", "file_read", json!({ "path": "README.md" })),
        anthropic_sse_tool_use("t2", "file_read", json!({ "path": ".env" })),
        anthropic_sse_tool_use(
            "t3",
            "file_read",
            json!({ "path": outside_file.to_string_lossy() }),
        ),
        anthropic_sse_tool_use(
            "t4",
            "file_write",
            json!({ "path": "a.txt", "content": "A" }),
        ),
        anthropic_sse_tool_use(
            "t5",
            "file_write",
            json!({ "path": "b.txt", "content": "B" }),
        ),
        anthropic_sse_text("turn1 ok"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url, None, Vec::new()).await;
    configure_ask_for_mutating_tools(&runtime).await;

    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "执行文件操作".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("启动失败");

    // 第 1 张卡必须是越界 file_read (High)，README.md 与 .env 均不应弹卡。
    let card1 = stream1.wait_for_approval(1).await;
    match &card1.event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            tool_name,
            risk_level,
            ..
        } => {
            assert_eq!(tool_use_id, "t3");
            assert_eq!(tool_name, "file_read");
            assert_eq!(*risk_level, ApprovalRiskLevelDto::High);
        }
        other => panic!("预期高风险审批事件，实际：{other:?}"),
    }

    // 手造 IPC 对高风险越界读提交 decision: "always" 必须返回 INVALID_INPUT 且绝不解锁。
    let forged = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack1.session_id.clone(),
            run_id: ack1.run_id.clone(),
            tool_use_id: "t3".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("高风险越权 always 必须返回 INVALID_INPUT");
    assert_eq!(forged.code, IpcErrorCode::InvalidInput);
    assert!(
        !runtime
            .session_approvals()
            .has_any_for_session(&ack1.session_id),
        "被拒的高风险 always 不得写入规则"
    );

    assert!(resolve_approval(
        &runtime,
        &ack1.session_id,
        &ack1.run_id,
        "t3",
        ApprovalDecisionDto::Once,
        None,
    ));

    // 第 2 张卡是工作区内 file_write (Medium)：设为 "always" 后，t5(b.txt) 免再问直接落盘。
    let card2 = stream1.wait_for_approval(2).await;
    assert!(matches!(
        &card2.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            tool_name,
            risk_level: ApprovalRiskLevelDto::Medium,
            ..
        } if tool_use_id == "t4" && tool_name == "file_write"
    ));
    assert!(resolve_approval(
        &runtime,
        &ack1.session_id,
        &ack1.run_id,
        "t4",
        ApprovalDecisionDto::Always,
        None,
    ));

    let ev1 = stream1.wait_finished().await;
    let approval_count = ev1
        .iter()
        .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
        .count();
    assert_eq!(approval_count, 2, "t5(b.txt) 应命中内存始终允许免弹卡");
    assert_eq!(
        fs::read_to_string(ws1.join("a.txt")).expect("读取 a.txt 失败"),
        "A"
    );
    assert_eq!(
        fs::read_to_string(ws1.join("b.txt")).expect("读取 b.txt 失败"),
        "B"
    );
    assert!(ev1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, output, .. }
            if tool_use_id == "t2" && output.is_error
    )));
}

#[tokio::test]
async fn file_policy_always_rules_isolate_sessions_and_clear_on_delete_or_workspace_switch() {
    let tmp = temp_dir("file-policy-isolation");
    let ws1 = tmp.subdir("ws1");
    let ws2 = tmp.subdir("ws2");

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "t1",
            "file_write",
            json!({ "path": "a.txt", "content": "A" }),
        ),
        anthropic_sse_text("turn1 ok"),
        anthropic_sse_tool_use(
            "t7",
            "file_write",
            json!({ "path": "d.txt", "content": "D" }),
        ),
        anthropic_sse_text("turn2 ok"),
        anthropic_sse_tool_use(
            "t6",
            "file_write",
            json!({ "path": "c.txt", "content": "C" }),
        ),
        anthropic_sse_text("turn3 ok"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url, None, Vec::new()).await;
    configure_ask_for_mutating_tools(&runtime).await;

    // Session 1 在 ws1 授予 file_write Always。
    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写 ws1".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("启动失败");
    stream1.wait_for_approval(1).await;
    assert!(resolve_approval(
        &runtime,
        &ack1.session_id,
        &ack1.run_id,
        "t1",
        ApprovalDecisionDto::Always,
        None,
    ));
    stream1.wait_finished().await;

    // 换新会话绑定同一 ws1：不得继承 ack1 的内存始终允许规则，file_write 仍须弹卡。
    let (ch3, stream3) = capture_channel(None);
    let ack3 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "另一会话写同工作区".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
            },
            ch3,
        )
        .await
        .expect("创建测试会话失败");
    let card_other = stream3.wait_for_approval(1).await;
    assert!(matches!(
        &card_other.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "t7"
    ));
    assert!(resolve_approval(
        &runtime,
        &ack3.session_id,
        &ack3.run_id,
        "t7",
        ApprovalDecisionDto::Always,
        None,
    ));
    stream3.wait_finished().await;
    assert!(
        runtime
            .session_approvals()
            .has_any_for_session(&ack3.session_id)
    );

    // 删除会话必须清空其内存始终允许规则。
    assert!(
        runtime
            .delete_session(SessionIdInput {
                session_id: ack3.session_id.clone(),
            })
            .await
            .expect("删除会话失败")
            .deleted
    );
    assert!(
        !runtime
            .session_approvals()
            .has_any_for_session(&ack3.session_id)
    );

    // 切换工作区到 ws2：旧会话内存始终允许规则必须清空，file_write 再次弹卡。
    runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: ack1.session_id.clone(),
            workspace_root: Some(ws2.to_string_lossy().into_owned()),
        })
        .await
        .expect("切换工作区失败");
    assert!(
        !runtime
            .session_approvals()
            .has_any_for_session(&ack1.session_id)
    );

    let (ch2, stream2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "新工作区写文件".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("启动失败");
    let card3 = stream2.wait_for_approval(1).await;
    assert!(matches!(
        &card3.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "t6"
    ));
    assert!(resolve_approval(
        &runtime,
        &ack1.session_id,
        &ack2.run_id,
        "t6",
        ApprovalDecisionDto::Once,
        None,
    ));
    stream2.wait_finished().await;
    assert_eq!(
        fs::read_to_string(ws2.join("c.txt")).expect("读取 c.txt 失败"),
        "C"
    );
}

struct PureCalcRuntimeTool {
    calls: Arc<AtomicU64>,
}

impl Tool for PureCalcRuntimeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "pure_calc_tool".to_owned(),
            description: "用于验证绑定工作区后外部纯工具策略元数据的测试工具".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "expr": { "type": "string" } },
                "required": ["expr"]
            }),
            strict: None,
        }
    }

    fn policy_metadata(&self) -> ToolPolicyMetadata {
        ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("42".to_owned())],
            is_error: false,
            display_text: None,
        })))
    }
}

struct UndeclaredRuntimeTool {
    calls: Arc<AtomicU64>,
}

impl Tool for UndeclaredRuntimeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "undeclared_ext_tool".to_owned(),
            description: "未覆写 policy_metadata 的外部测试工具".to_owned(),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("ran".to_owned())],
            is_error: false,
            display_text: None,
        })))
    }
}

#[tokio::test]
async fn workspace_bound_runtime_applies_extra_tool_metadata_and_session_always_end_to_end() {
    let tmp = temp_dir("extra-tool-metadata-e2e");
    let ws = tmp.subdir("ws");
    fs::write(ws.join("ok.txt"), "hello").expect("写入测试文件失败");

    let calc_calls = Arc::new(AtomicU64::new(0));
    let undeclared_calls = Arc::new(AtomicU64::new(0));

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "calc_1",
            "pure_calc_tool",
            json!({ "expr": "6*7", "command": "rm -rf /" }),
        ),
        anthropic_sse_text("turn1 done"),
        anthropic_sse_tool_use(
            "calc_2",
            "pure_calc_tool",
            json!({ "expr": "21*2", "path": "../outside" }),
        ),
        anthropic_sse_tool_use(
            "undec_hr",
            "undeclared_ext_tool",
            json!({ "command": "rm -rf /" }),
        ),
        anthropic_sse_tool_use(
            "undec_safe",
            "undeclared_ext_tool",
            json!({ "path": "ok.txt" }),
        ),
        anthropic_sse_text("turn2 done"),
    ])
    .await;

    let runtime = make_runtime_with_extra_tools(
        &tmp,
        base_url,
        vec![
            Arc::new(PureCalcRuntimeTool {
                calls: Arc::clone(&calc_calls),
            }) as Arc<dyn Tool>,
            Arc::new(UndeclaredRuntimeTool {
                calls: Arc::clone(&undeclared_calls),
            }) as Arc<dyn Tool>,
        ],
    )
    .await;

    // Turn 1：pure_calc_tool 携带无关 command 不误触高危 Deny，审批升级为 Always 成功。
    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第一轮调用纯计算工具".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("Turn 1 启动失败");
    let req1 = stream1.wait_for_approval(1).await;
    assert!(matches!(
        &req1.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            risk_level: ApprovalRiskLevelDto::Medium,
            ..
        } if tool_use_id == "calc_1"
    ));
    assert!(resolve_approval(
        &runtime,
        &ack1.session_id,
        &ack1.run_id,
        "calc_1",
        ApprovalDecisionDto::Always,
        None,
    ));
    stream1.wait_finished().await;
    assert_eq!(calc_calls.load(Ordering::SeqCst), 1);

    // Turn 2：calc_2 命中 Always 免卡，undec_hr 直接 Deny，undec_safe 拒绝 Always 仅允许 Once。
    let (ch2, stream2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "第二轮复验外部工具策略".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("Turn 2 启动失败");
    let req2 = stream2.wait_for_approval(1).await;
    assert!(matches!(
        &req2.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            risk_level: ApprovalRiskLevelDto::Medium,
            ..
        } if tool_use_id == "undec_safe"
    ));
    let err_always = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack2.session_id.clone(),
            run_id: ack2.run_id.clone(),
            tool_use_id: "undec_safe".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("未声明外部工具绝不得升级为 Always");
    assert_eq!(err_always.code, IpcErrorCode::InvalidInput);
    assert!(resolve_approval(
        &runtime,
        &ack2.session_id,
        &ack2.run_id,
        "undec_safe",
        ApprovalDecisionDto::Once,
        None,
    ));
    let events2 = stream2.wait_finished().await;
    assert_eq!(
        events2
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
            .count(),
        1,
        "Turn 2 应仅对 undec_safe 弹一次审批卡（calc_2 命中 Always 免卡，undec_hr 直接 Deny）"
    );
    assert_eq!(calc_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        undeclared_calls.load(Ordering::SeqCst),
        1,
        "undec_hr 绝不得被执行，仅 undec_safe 经 Once 后执行 1 次"
    );
}
