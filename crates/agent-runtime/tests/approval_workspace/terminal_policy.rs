use std::fs;

use agent_core::RiskLevel;
use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, ChatStreamEvent, IpcErrorCode, ResolveApprovalInput,
    SendMessageInput,
};
#[cfg(windows)]
use agent_runtime::{SetTerminalShellInput, TerminalShellPreferenceDto};
use approval_policy::{PolicyEffect, PolicyRule, RuleMatcher, WorkspaceBoundary};
use serde_json::json;

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};

use super::support::{
    assert_and_resolve_approvals, configure_ask_for_mutating_tools, make_configured_runtime,
    resolve_approval, temp_dir,
};

/// 合并原 3 组安全前缀/精确命令 SSE E2E 接线测试（细粒度词法变体矩阵归属 `command-guard` 与 `approval::tests`）。
#[tokio::test]
async fn terminal_safe_prefix_and_cat_always_recheck_end_to_end() {
    let tmp = temp_dir("terminal-prefix-e2e");
    let ws = tmp.subdir("ws");
    let outside = tmp.subdir("outside");
    fs::write(ws.join("README.md"), "hello").expect("写入 README 失败");

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use("c_hr", "exec", json!({ "command": "rm -rf /" })),
        anthropic_sse_tool_use("c_gs1", "exec", json!({ "command": "git status" })),
        anthropic_sse_tool_use("c_gs2", "exec", json!({ "command": "git status --short" })),
        anthropic_sse_tool_use(
            "c_gs_out",
            "exec",
            json!({ "command": "git status", "cwd": outside.to_string_lossy() }),
        ),
        anthropic_sse_tool_use(
            "c_gs_redir",
            "exec",
            json!({ "command": "(git status) > .env" }),
        ),
        anthropic_sse_tool_use(
            "c_gd_flag",
            "exec",
            json!({ "command": "git diff --no-index a b" }),
        ),
        anthropic_sse_tool_use("c_cat1", "exec", json!({ "command": "cat README.md" })),
        anthropic_sse_tool_use("c_cat_same", "exec", json!({ "command": "cat README.md" })),
        anthropic_sse_tool_use("c_cat_env", "exec", json!({ "command": "cat .env" })),
        anthropic_sse_text("terminal prefix & cat checks done"),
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
    configure_ask_for_mutating_tools(&runtime).await;
    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "终端策略安全前缀与精确命令 E2E 接线".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("创建测试会话失败");

    let expected: &[(&str, ApprovalRiskLevelDto, ApprovalDecisionDto)] = &[
        (
            "c_gs1",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Always,
        ),
        (
            "c_gs_out",
            ApprovalRiskLevelDto::High,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gs_redir",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gd_flag",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_cat1",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Always,
        ),
        (
            "c_cat_env",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
    ];
    assert_and_resolve_approvals(&runtime, &stream, &ack.session_id, &ack.run_id, expected).await;

    let events = stream.wait_finished().await;
    assert!(events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, output, .. }
            if tool_use_id == "c_hr" && output.is_error
    )));
    for auto_allowed in ["c_gs2", "c_cat_same"] {
        assert!(
            events.iter().any(|e| matches!(
                &e.event,
                ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == auto_allowed
            )),
            "已始终允许的 {auto_allowed} 应直接执行完成"
        );
    }
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
            .count(),
        expected.len(),
        "高危 c_hr 与已始终允许的 c_gs2/c_cat_same 不得弹审批卡"
    );
}

#[tokio::test]
async fn terminal_explicit_ask_rule_blocks_always_upgrade() {
    let tmp = temp_dir("terminal-explicit-ask");
    let ws = tmp.subdir("ws");
    let explicit_ask = PolicyRule {
        id: "org-explicit-ask-git-status".into(),
        effect: PolicyEffect::ask(RiskLevel::Medium),
        matcher: RuleMatcher {
            tool_name: Some("exec".into()),
            workspace_boundary: WorkspaceBoundary::Any,
            path_pattern: None,
            command_pattern: Some("git status*".into()),
        },
        reason: "基线显式要求每次确认 git status".into(),
    };
    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use("e_1", "exec", json!({ "command": "git status" })),
        anthropic_sse_text("explicit ask ok"),
    ])
    .await;

    let runtime = make_configured_runtime(&tmp, base_url, None, vec![explicit_ask]).await;
    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "测试显式 Ask".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("创建测试会话失败");
    stream.wait_for_approval(1).await;
    let err = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "e_1".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("显式 Ask 规则命中的调用必须拒绝 always 升级");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(resolve_approval(
        &runtime,
        &ack.session_id,
        &ack.run_id,
        "e_1",
        ApprovalDecisionDto::Deny,
        None,
    ));
    stream.wait_finished().await;
}
