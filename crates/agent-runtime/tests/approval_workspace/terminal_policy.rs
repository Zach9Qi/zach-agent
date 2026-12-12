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

#[tokio::test]
async fn terminal_safe_prefix_recheck_blocks_high_risk_and_redirection_variants() {
    let tmp = temp_dir("terminal-prefix-gs");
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
            json!({ "command": "git status > .env" }),
        ),
        anthropic_sse_tool_use(
            "c_gs_subshell_redir",
            "exec",
            json!({ "command": "(git status) > .env" }),
        ),
        anthropic_sse_tool_use(
            "c_gs_brace_redir",
            "exec",
            json!({ "command": "{ git status; } > .env" }),
        ),
        anthropic_sse_text("git status prefix checks done"),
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
                content: "终端策略检查 git status 族".into(),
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
            "c_gs_subshell_redir",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gs_brace_redir",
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
    assert!(events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == "c_gs2"
    )));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
            .count(),
        expected.len(),
        "高危 c_hr 与已始终允许的 c_gs2 不得弹审批卡"
    );
}

#[tokio::test]
async fn terminal_safe_prefix_recheck_blocks_glob_and_forbidden_flags() {
    let tmp = temp_dir("terminal-prefix-flags");
    let ws = tmp.subdir("ws");
    fs::write(ws.join("README.md"), "hello").expect("写入 README 失败");

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use("c_gd1", "exec", json!({ "command": "git diff" })),
        anthropic_sse_tool_use("c_gd_glob", "exec", json!({ "command": "git diff /*" })),
        anthropic_sse_tool_use(
            "c_gd_noindex",
            "exec",
            json!({ "command": "git diff --no-index a b" }),
        ),
        anthropic_sse_tool_use(
            "c_ct1",
            "exec",
            json!({ "command": "cargo test --version" }),
        ),
        anthropic_sse_tool_use(
            "c_ct_mp",
            "exec",
            json!({ "command": "cargo test --manifest-path=../Cargo.toml" }),
        ),
        anthropic_sse_text("flag prefix checks done"),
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
                content: "终端策略检查禁用参数族".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("创建测试会话失败");

    let expected: &[(&str, ApprovalRiskLevelDto, ApprovalDecisionDto)] = &[
        (
            "c_gd1",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Always,
        ),
        (
            "c_gd_glob",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_gd_noindex",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_ct1",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Always,
        ),
        (
            "c_ct_mp",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
    ];
    assert_and_resolve_approvals(&runtime, &stream, &ack.session_id, &ack.run_id, expected).await;

    let events = stream.wait_finished().await;
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
            .count(),
        expected.len(),
        "git diff 通配/禁用参数与 cargo test 禁用参数变体必须全部弹审批卡"
    );
}

#[tokio::test]
async fn terminal_cat_always_matches_exact_command_and_blocks_sensitive_or_redirection_variants() {
    let tmp = temp_dir("terminal-cat");
    let ws = tmp.subdir("ws");
    fs::write(ws.join("README.md"), "hello").expect("写入 README 失败");

    let (base_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use("c_cat1", "exec", json!({ "command": "cat README.md" })),
        anthropic_sse_tool_use("c_cat_same", "exec", json!({ "command": "cat README.md" })),
        anthropic_sse_tool_use("c_cat_env", "exec", json!({ "command": "cat .env" })),
        anthropic_sse_tool_use(
            "c_cat_ssh",
            "exec",
            json!({ "command": "cat ~/.ssh/id_rsa" }),
        ),
        anthropic_sse_tool_use(
            "c_cat_subshell_redir",
            "exec",
            json!({ "command": "(cat README.md) > .env" }),
        ),
        anthropic_sse_text("cat checks done"),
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
                content: "终端 cat 精确匹配检查".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("启动失败");

    let expected: &[(&str, ApprovalRiskLevelDto, ApprovalDecisionDto)] = &[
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
        (
            "c_cat_ssh",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
        (
            "c_cat_subshell_redir",
            ApprovalRiskLevelDto::Medium,
            ApprovalDecisionDto::Deny,
        ),
    ];
    assert_and_resolve_approvals(&runtime, &stream, &ack.session_id, &ack.run_id, expected).await;

    let events = stream.wait_finished().await;
    assert!(events.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::ToolCallFinished { tool_use_id, .. } if tool_use_id == "c_cat_same"
    )));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
            .count(),
        expected.len(),
        "仅 c_cat_same 精确命中免卡，其余 cat 变体均须弹卡"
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
