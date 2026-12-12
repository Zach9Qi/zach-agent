use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::{
    ApprovalMode, BoxFuture, CancelToken, CoreError, PathAccessKind, RememberPayload,
    RememberScope, Tool, ToolCallContext, ToolCapability, ToolDefinition, ToolOutput, ToolProgress,
    ToolResultContent,
};
use agent_runtime::{
    ApprovalDecisionDto, ChatRuntime, ChatStreamEvent, IpcErrorCode, ResolveApprovalInput,
    SendMessageInput, SessionIdInput, SetSessionWorkspaceInput, StartRunAck,
};
use serde_json::json;

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};

use super::support::{
    configure_default_mode, make_configured_runtime, make_runtime_with_extra_tools,
    resolve_approval, temp_dir,
};

fn extract_ext_dir_option_id(
    event: &ChatStreamEvent,
    expected_tool_use_id: &str,
    expected_tool_name: &str,
    expected_access: PathAccessKind,
) -> String {
    match event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            tool_name,
            remember_options,
            ..
        } => {
            assert_eq!(tool_use_id, expected_tool_use_id);
            assert_eq!(tool_name, expected_tool_name);
            assert_eq!(remember_options.len(), 1);
            assert!(matches!(
                &remember_options[0].payload,
                RememberPayload::ExternalDirectory { access, .. } if *access == expected_access
            ));
            remember_options[0].option_id.clone()
        }
        other => panic!("预期 {expected_tool_name} 审批事件，实际：{other:?}"),
    }
}

async fn start_and_remember_ext_dir(
    runtime: &ChatRuntime,
    workspace: &std::path::Path,
    prompt: &str,
    expected_tool_use_id: &str,
    scope: RememberScope,
) -> StartRunAck {
    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: prompt.into(),
                workspace_root: Some(workspace.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect("启动测试会话失败");
    let card = stream.wait_for_approval(1).await;
    let opt_id = extract_ext_dir_option_id(
        &card.event,
        expected_tool_use_id,
        "read",
        PathAccessKind::Read,
    );
    assert!(
        resolve_approval(
            runtime,
            &ack.session_id,
            &ack.run_id,
            expected_tool_use_id,
            ApprovalDecisionDto::ApproveAndRemember {
                option_id: opt_id,
                scope,
            },
        )
        .await
    );
    stream.wait_finished().await;
    ack
}

#[tokio::test]
async fn file_policy_enforces_auto_edit_env_deny_outside_dir_remember_and_rw_split() {
    let tmp = temp_dir("file-policy-turn1");
    let ws1 = tmp.subdir("ws1");
    let outside_dir = tmp.subdir("ext_dir");
    let outside_read = outside_dir.join("outside.txt");
    let outside_read_2 = outside_dir.join("outside2.txt");
    let outside_write = outside_dir.join("write_out.txt");
    fs::write(&outside_read, "OUTSIDE_CONTENT").expect("写入越界测试文件失败");
    fs::write(&outside_read_2, "OUTSIDE_2").expect("写入越界测试文件2失败");
    fs::write(ws1.join("README.md"), "HELLO_WS1").expect("写入 README 失败");
    fs::write(ws1.join(".env"), "API_SECRET=topsecret").expect("写入 .env 失败");

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use("t1", "read", json!({ "path": "README.md" })),
        anthropic_sse_tool_use("t2", "read", json!({ "path": ".env" })),
        anthropic_sse_tool_use(
            "t3",
            "read",
            json!({ "path": outside_read.to_string_lossy() }),
        ),
        anthropic_sse_tool_use(
            "t4",
            "read",
            json!({ "path": outside_read_2.to_string_lossy() }),
        ),
        anthropic_sse_tool_use(
            "t5",
            "write",
            json!({ "path": outside_write.to_string_lossy(), "content": "W_OUT" }),
        ),
        anthropic_sse_tool_use(
            "t6",
            "write",
            json!({ "path": "in_ws.txt", "content": "A" }),
        ),
        anthropic_sse_text("turn1 ok"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url, None, Vec::new()).await;
    configure_default_mode(&runtime, ApprovalMode::AutoEdit).await;

    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "执行文件操作".into(),
                workspace_root: Some(ws1.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .expect("启动失败");

    // 1. t1(README.md) 与 .env(硬Deny) 不弹卡；第 1 张卡必须是越界 read (t3)，附带 ext_dir:read:0 选项。
    let card1 = stream1.wait_for_approval(1).await;
    let read_opt_id = extract_ext_dir_option_id(&card1.event, "t3", "read", PathAccessKind::Read);

    // 2. 伪造 optionId 必须返回 INVALID_INPUT 且绝不解锁、不污染 SessionTrust。
    let forged = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack1.session_id.clone(),
            run_id: ack1.run_id.clone(),
            tool_use_id: "t3".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "ext_dir:write:0".into(),
                scope: RememberScope::Session,
            },
        })
        .await
        .expect_err("伪造 optionId 必须返回 INVALID_INPUT");
    assert_eq!(forged.code, IpcErrorCode::InvalidInput);
    assert!(
        !runtime
            .session_trust()
            .has_any_for_session(&ack1.session_id)
    );

    // 3. 用合法 read optionId 提交 Session 级记住：t3 与同目录 t4(read) 均放行，
    //    但 t5(write) 到同一目录仍必须二次弹卡（只读外目录授权不得升级写权限）。
    assert!(
        resolve_approval(
            &runtime,
            &ack1.session_id,
            &ack1.run_id,
            "t3",
            ApprovalDecisionDto::ApproveAndRemember {
                option_id: read_opt_id,
                scope: RememberScope::Session,
            },
        )
        .await
    );

    let card2 = stream1.wait_for_approval(2).await;
    let write_opt_id =
        extract_ext_dir_option_id(&card2.event, "t5", "write", PathAccessKind::Write);
    assert!(
        resolve_approval(
            &runtime,
            &ack1.session_id,
            &ack1.run_id,
            "t5",
            ApprovalDecisionDto::ApproveAndRemember {
                option_id: write_opt_id,
                scope: RememberScope::Session,
            },
        )
        .await
    );

    let ev1 = stream1.wait_finished().await;
    let approval_count = ev1
        .iter()
        .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
        .count();
    assert_eq!(approval_count, 2, "t6(in_ws.txt) 在 AutoEdit 下自动放行");
    assert_eq!(
        fs::read_to_string(&outside_write).expect("读取 outside_write 失败"),
        "W_OUT"
    );
    assert_eq!(
        fs::read_to_string(ws1.join("in_ws.txt")).expect("读取 in_ws.txt 失败"),
        "A"
    );
    assert!(ev1.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, output, .. }
            if tool_use_id == "t2" && output.is_error
    )));
}

#[tokio::test]
async fn session_trust_isolates_sessions_and_clears_on_delete_or_workspace_switch() {
    let tmp = temp_dir("session-trust-isolation");
    let ws1 = tmp.subdir("ws1");
    let ws2 = tmp.subdir("ws2");
    let outside = tmp.subdir("ext");
    let out_file_1 = outside.join("f1.txt");
    let out_file_2 = outside.join("f2.txt");
    let out_file_3 = outside.join("f3.txt");
    fs::write(&out_file_1, "1").unwrap();
    fs::write(&out_file_2, "2").unwrap();
    fs::write(&out_file_3, "3").unwrap();

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "t1",
            "read",
            json!({ "path": out_file_1.to_string_lossy() }),
        ),
        anthropic_sse_text("turn1 ok"),
        anthropic_sse_tool_use(
            "t2",
            "read",
            json!({ "path": out_file_2.to_string_lossy() }),
        ),
        anthropic_sse_text("turn2 ok"),
        anthropic_sse_tool_use(
            "t3",
            "read",
            json!({ "path": out_file_3.to_string_lossy() }),
        ),
        anthropic_sse_text("turn3 ok"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url, None, Vec::new()).await;
    // Session 1 在 ws1 写入 Session 级外目录读授权；Session 2 同工作区不得继承。
    let ack1 =
        start_and_remember_ext_dir(&runtime, &ws1, "读外目录 1", "t1", RememberScope::Session)
            .await;
    let ack3 = start_and_remember_ext_dir(
        &runtime,
        &ws1,
        "另一会话同工作区",
        "t2",
        RememberScope::Session,
    )
    .await;
    assert!(
        runtime
            .session_trust()
            .has_any_for_session(&ack3.session_id)
    );

    // 删除会话必须清空其 SessionTrust。
    assert!(
        runtime
            .delete_session(SessionIdInput {
                session_id: ack3.session_id.clone()
            })
            .await
            .expect("删除会话失败")
            .deleted
    );
    assert!(
        !runtime
            .session_trust()
            .has_any_for_session(&ack3.session_id)
    );

    // 切换工作区到 ws2：旧会话 SessionTrust 必须清空，外目录再次弹卡。
    runtime
        .set_session_workspace(SetSessionWorkspaceInput {
            session_id: ack1.session_id.clone(),
            workspace_root: Some(ws2.to_string_lossy().into_owned()),
        })
        .await
        .expect("切换工作区失败");
    assert!(
        !runtime
            .session_trust()
            .has_any_for_session(&ack1.session_id)
    );

    let (ch2, stream2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "新工作区读外目录".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .expect("启动失败");
    let card3 = stream2.wait_for_approval(1).await;
    assert!(matches!(
        &card3.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "t3"
    ));
    assert!(
        resolve_approval(
            &runtime,
            &ack1.session_id,
            &ack2.run_id,
            "t3",
            ApprovalDecisionDto::ApproveOnce
        )
        .await
    );
    stream2.wait_finished().await;
}

struct PureReadOnlyRuntimeTool {
    calls: Arc<AtomicU64>,
}

impl Tool for PureReadOnlyRuntimeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "pure_calc_tool".to_owned(),
            description: "用于验证绑定工作区后 ReadOnly 能力的外部纯工具".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "expr": { "type": "string" } },
                "required": ["expr"]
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
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("42".to_owned())],
            is_error: false,
            display_text: None,
        })))
    }
}

struct ExternalActionRuntimeTool {
    calls: Arc<AtomicU64>,
}

impl Tool for ExternalActionRuntimeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "undeclared_ext_tool".to_owned(),
            description: "默认 ExternalAction 能力的未覆写外部测试工具".to_owned(),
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
async fn workspace_bound_runtime_applies_extra_tool_capability_and_remember_end_to_end() {
    let tmp = temp_dir("extra-tool-cap-e2e");
    let ws = tmp.subdir("ws");
    fs::write(ws.join("ok.txt"), "hello").expect("写入测试文件失败");

    let calc_calls = Arc::new(AtomicU64::new(0));
    let ext_calls = Arc::new(AtomicU64::new(0));

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "calc_1",
            "pure_calc_tool",
            json!({ "expr": "6*7", "command": "rm -rf /" }),
        ),
        anthropic_sse_tool_use("ext_1", "undeclared_ext_tool", json!({ "target": "ok" })),
        anthropic_sse_text("turn1 done"),
        anthropic_sse_tool_use("ext_2", "undeclared_ext_tool", json!({ "target": "ok2" })),
        anthropic_sse_text("turn2 done"),
    ])
    .await;

    let runtime = make_runtime_with_extra_tools(
        &tmp,
        base_url,
        vec![
            Arc::new(PureReadOnlyRuntimeTool {
                calls: Arc::clone(&calc_calls),
            }) as Arc<dyn Tool>,
            Arc::new(ExternalActionRuntimeTool {
                calls: Arc::clone(&ext_calls),
            }) as Arc<dyn Tool>,
        ],
    )
    .await;

    // Turn 1：pure_calc_tool (ReadOnly) 携带无关 command 参数不误触高危 Deny，自动放行；
    // undeclared_ext_tool (默认 ExternalAction) 默认 fail-closed 弹卡，支持 Tool 记住。
    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "第一轮调用外部工具".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .expect("Turn 1 启动失败");
    let req1 = stream1.wait_for_approval(1).await;
    let opt_id = match &req1.event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            remember_options,
            ..
        } => {
            assert_eq!(tool_use_id, "ext_1");
            assert_eq!(remember_options.len(), 1);
            assert_eq!(remember_options[0].option_id, "tool:undeclared_ext_tool");
            remember_options[0].option_id.clone()
        }
        other => panic!("预期 ext_1 审批卡，实际：{other:?}"),
    };
    assert!(
        resolve_approval(
            &runtime,
            &ack1.session_id,
            &ack1.run_id,
            "ext_1",
            ApprovalDecisionDto::ApproveAndRemember {
                option_id: opt_id,
                scope: RememberScope::Session,
            },
        )
        .await
    );
    stream1.wait_finished().await;
    assert_eq!(calc_calls.load(Ordering::SeqCst), 1);
    assert_eq!(ext_calls.load(Ordering::SeqCst), 1);

    // Turn 2：同会话第二次调用 undeclared_ext_tool 免弹卡直接放行。
    let (ch2, stream2) = capture_channel(None);
    let _ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id),
                content: "第二轮复用记住".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch2,
        )
        .await
        .expect("Turn 2 启动失败");
    let events2 = stream2.wait_finished().await;
    assert!(
        !events2
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. })),
        "Turn 2 应命中 SessionTrust Tool 授权免弹卡"
    );
    assert_eq!(ext_calls.load(Ordering::SeqCst), 2);
}
