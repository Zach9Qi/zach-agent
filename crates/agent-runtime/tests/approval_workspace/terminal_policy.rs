use std::fs;
use std::sync::Arc;

use agent_core::{
    ApprovalMode, ApprovalPrompt, BeforeToolCall, BoxFuture, CoreError, Hook, RememberScope,
    ToolHookDecision,
};
use agent_runtime::{
    ApprovalDecisionDto, ChatStreamEvent, IpcErrorCode, ResolveApprovalInput, SendMessageInput,
};
#[cfg(windows)]
use agent_runtime::{SetTerminalShellInput, TerminalShellPreferenceDto};
use serde_json::json;

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};

use super::support::{
    assert_and_resolve_approvals, configure_default_mode, make_configured_runtime,
    resolve_approval, temp_dir,
};

#[tokio::test]
async fn terminal_safe_prefix_and_redirection_checks_end_to_end() {
    let tmp = temp_dir("terminal-prefix-e2e");
    let ws = tmp.subdir("ws");
    let outside = tmp.subdir("outside");
    fs::write(ws.join("README.md"), "hello").expect("写入 README 失败");

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use("c_hr", "exec", json!({ "command": "rm -rf /" })),
        anthropic_sse_tool_use("c_gs1", "exec", json!({ "command": "git status" })),
        anthropic_sse_tool_use("c_cargo_1", "exec", json!({ "command": "cargo version" })),
        anthropic_sse_tool_use(
            "c_cargo_2",
            "exec",
            json!({ "command": "cargo version --verbose" }),
        ),
        anthropic_sse_tool_use(
            "c_out",
            "exec",
            json!({ "command": "git status", "cwd": outside.to_string_lossy() }),
        ),
        anthropic_sse_tool_use(
            "c_redir",
            "exec",
            json!({ "command": "(cargo version) > .env" }),
        ),
        anthropic_sse_tool_use(
            "c_cargo_flag",
            "exec",
            json!({ "command": "cargo version --manifest-path ../Cargo.toml" }),
        ),
        anthropic_sse_text("terminal prefix checks done"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url, None, Vec::new()).await;
    #[cfg(windows)]
    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::WindowsPowerShell),
        })
        .await
        .expect("配置 Windows 测试 shell 失败");
    configure_default_mode(&runtime, ApprovalMode::AutoEdit).await;

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "终端策略安全前缀与禁止记住特征 E2E 验证".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect("创建测试会话失败");

    // 预期仅 c_cargo_1（带前缀记住选项）、c_out（外目录 cwd）、c_redir（空记住选项）、c_cargo_flag（空记住选项）弹卡；
    // c_hr 硬 Deny、c_gs1（只读内置白名单）与 c_cargo_2（同轮刚记住的 cargo version 前缀）免弹卡！
    let expected: &[(&str, &str, ApprovalDecisionDto)] = &[
        (
            "c_cargo_1",
            "exec",
            ApprovalDecisionDto::ApproveAndRemember {
                option_id: "cmd_prefix:cargo_version".into(),
                scope: RememberScope::Session,
            },
        ),
        (
            "c_out",
            "exec",
            ApprovalDecisionDto::Deny {
                feedback: Some("拒绝工作区外执行".into()),
            },
        ),
        (
            "c_redir",
            "exec",
            ApprovalDecisionDto::Deny { feedback: None },
        ),
        (
            "c_cargo_flag",
            "exec",
            ApprovalDecisionDto::Deny { feedback: None },
        ),
    ];
    assert_and_resolve_approvals(&runtime, &stream, &ack.session_id, &ack.run_id, expected).await;

    let events = stream.wait_finished().await;
    assert!(events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, output, .. }
            if tool_use_id == "c_hr" && output.is_error
    )));
    for auto_allowed in ["c_gs1", "c_cargo_2"] {
        assert!(
            events.iter().any(|e| matches!(
                &e.event,
                ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == auto_allowed
            )),
            "{auto_allowed} 应直接执行完成"
        );
    }
    let cards: Vec<&ChatStreamEvent> = events
        .iter()
        .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
        .map(|e| &e.event)
        .collect();
    assert_eq!(cards.len(), expected.len());
    // 复核重定向与高危参数卡的 rememberOptions 必须为空。
    for card in cards {
        if let ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            remember_options,
            ..
        } = card
            && matches!(tool_use_id.as_str(), "c_redir" | "c_cargo_flag")
        {
            assert!(
                remember_options.is_empty(),
                "{tool_use_id} 不得生成任何 rememberOptions: {remember_options:?}"
            );
        }
    }
}

struct TighteningApprovalHook;

impl Hook for TighteningApprovalHook {
    fn before_tool<'a>(
        &'a self,
        call: &'a BeforeToolCall<'_>,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        Box::pin(std::future::ready(Ok(ToolHookDecision::RequireApproval(
            ApprovalPrompt {
                tool_use_id: call.tool_use_id.to_owned(),
                tool_name: call.tool_name.to_owned(),
                reason: "外部扩展 Hook 强制人工确认".to_owned(),
                remember_options: Vec::new(),
            },
        ))))
    }
}

#[tokio::test]
async fn external_tightening_hook_strips_remember_options_end_to_end() {
    let tmp = temp_dir("terminal-tightening-hook");
    let ws = tmp.subdir("ws");
    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use("e_1", "exec", json!({ "command": "cargo version" })),
        anthropic_sse_text("tightening hook ok"),
    ])
    .await;

    let hooks: Vec<Arc<dyn Hook>> = vec![Arc::new(TighteningApprovalHook)];
    let runtime = make_configured_runtime(&tmp, base_url, None, hooks).await;
    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "测试外部 Hook 收紧".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .expect("创建测试会话失败");
    let card = stream.wait_for_approval(1).await;
    assert!(matches!(
        &card.event,
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            remember_options,
            reason,
            ..
        } if tool_use_id == "e_1"
            && remember_options.is_empty()
            && reason.contains("外部扩展 Hook 强制人工确认")
    ));

    let err = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "e_1".into(),
            decision: ApprovalDecisionDto::ApproveAndRemember {
                option_id: "cmd_prefix:cargo_version".into(),
                scope: RememberScope::Session,
            },
        })
        .await
        .expect_err("多 Hook 汇聚清空 rememberOptions 后禁止记住");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(
        resolve_approval(
            &runtime,
            &ack.session_id,
            &ack.run_id,
            "e_1",
            ApprovalDecisionDto::Deny { feedback: None },
        )
        .await
    );
    stream.wait_finished().await;
}
