use std::fs;
use std::sync::Arc;

use agent_core::{RiskLevel, ToolCallContext, ToolHookDecision};
use agent_runtime::{
    ApprovalRiskLevelDto, BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto, ChatRuntime,
    CustomPolicyRuleDto, PersistentPolicyConfig, PolicyEffectKindDto, SafeCommandPrefix,
    SaveSecurityPolicyInput, SessionAlwaysGrant, SessionApprovalHook, SessionApprovalStore,
    WorkspaceBoundaryDto, build_policy_config_from_settings,
    build_workspace_tools_and_engine_with_policy, validate_custom_policy_rule,
};
use approval_policy::ApprovalPolicyEngine;
use serde_json::json;

use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::temp_dir;

fn sample_security_policy_input() -> SaveSecurityPolicyInput {
    SaveSecurityPolicyInput {
        builtin_defaults: BuiltinToolDefaultsDto {
            file_read: BuiltinToolPolicyActionDto::Allow,
            file_list: BuiltinToolPolicyActionDto::Allow,
            file_write: BuiltinToolPolicyActionDto::Allow,
            file_edit: BuiltinToolPolicyActionDto::Deny,
            terminal_exec: BuiltinToolPolicyActionDto::Ask,
            ..BuiltinToolDefaultsDto::default()
        },
        custom_rules: vec![CustomPolicyRuleDto {
            id: "rule-docs-confirm".into(),
            effect: PolicyEffectKindDto::Ask,
            risk_level: Some(ApprovalRiskLevelDto::Medium),
            tool_name: None,
            workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
            path_pattern: Some("My Docs/**".into()),
            command_pattern: None,
            reason: "修改文档目录前二次确认".into(),
        }],
        denied_path_patterns: vec!["**/.env".into(), "**/*.secret".into()],
    }
}

#[tokio::test]
async fn persistent_policy_persists_defaults_clears_session_cache_and_reloads() {
    let tmp = temp_dir("policy-persist-reload");
    let ws = tmp.workspace("repo");
    let ws_str = ws.to_string_lossy().into_owned();

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t024-policy",
        driver,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .unwrap()
        .with_policy_path(tmp.policy_path());

    assert_eq!(
        runtime.get_security_policy().builtin_defaults,
        BuiltinToolDefaultsDto {
            file_read: BuiltinToolPolicyActionDto::Allow,
            file_list: BuiltinToolPolicyActionDto::Allow,
            file_write: BuiltinToolPolicyActionDto::Allow,
            file_edit: BuiltinToolPolicyActionDto::Allow,
            terminal_exec: BuiltinToolPolicyActionDto::Allow,
            terminal_list: BuiltinToolPolicyActionDto::Allow,
            terminal_read: BuiltinToolPolicyActionDto::Allow,
            terminal_read_user: BuiltinToolPolicyActionDto::Ask,
            terminal_interrupt: BuiltinToolPolicyActionDto::Allow,
        }
    );

    let _ = runtime.session_approvals().insert_grant(
        "sess-1",
        &ws_str,
        SessionAlwaysGrant::WorkspacePathTool("file_write".into()),
    );
    assert!(runtime.session_approvals().has_any_for_session("sess-1"));

    let saved_dto = runtime
        .save_security_policy(sample_security_policy_input())
        .await
        .unwrap();
    assert!(saved_dto.enable_high_risk_command_baseline);
    assert_eq!(saved_dto.default_denied_path_patterns.len(), 9);
    assert!(
        !runtime.session_approvals().has_any_for_session("sess-1"),
        "保存策略后必须立即清空全部会话内存始终允许缓存"
    );

    let reloaded = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::new(TestCredentialStore::with_driver(
            "zach-agent-t024-policy-2",
            Arc::new(MemoryDriver::default()),
        )),
        no_proxy_client(),
    )
    .unwrap()
    .with_policy_path(tmp.policy_path());
    assert_eq!(reloaded.get_security_policy(), saved_dto);
}

#[tokio::test]
async fn persistent_policy_enforces_five_tool_defaults_custom_ask_and_denied_paths() {
    let tmp = temp_dir("policy-enforce");
    let ws = tmp.workspace("repo");
    let outside_dir = tmp.workspace("outside");
    fs::write(ws.join("a.txt"), "hello").unwrap();
    fs::write(ws.join("token.secret"), "top-secret").unwrap();
    fs::write(outside_dir.join("out.txt"), "outside").unwrap();
    let ws_str = ws.to_string_lossy().into_owned();

    let input = sample_security_policy_input();
    let persisted = PersistentPolicyConfig {
        builtin_defaults: input.builtin_defaults,
        custom_rules: input.custom_rules,
        denied_path_patterns: input.denied_path_patterns,
    };
    let shell = crate::common::test_shell();
    let (tools, engine) =
        build_workspace_tools_and_engine_with_policy(&ws_str, &persisted, &[], Some(&shell))
            .expect("构建工作区工具与策略引擎失败");

    let call = |id: &str, name: &str, args| ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: id.into(),
        tool_name: name.into(),
        arguments: args,
    };

    // 1. file_write 默认 allow：工作区内放行，工作区外仍升格 Ask(High)。
    assert_eq!(
        engine
            .evaluate(&call(
                "tu-1",
                "file_write",
                json!({ "path": "notes.txt", "content": "ok" })
            ))
            .decision,
        ToolHookDecision::Allow
    );
    assert!(matches!(
        engine
            .evaluate(&call(
                "tu-2",
                "file_write",
                json!({ "path": outside_dir.join("out.txt").to_string_lossy(), "content": "nope" })
            ))
            .decision,
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::High,
            ..
        }
    ));

    // 2. file_edit 默认 deny：工作区内直接拒绝。
    assert!(matches!(
        engine
            .evaluate(&call(
                "tu-3",
                "file_edit",
                json!({ "path": "a.txt", "old_string": "hello", "new_string": "hi" })
            ))
            .decision,
        ToolHookDecision::Deny { .. }
    ));

    // 3. terminal_exec 保持 ask：SessionApprovalHook 仍允许会话“始终允许”放行安全前缀。
    let store = Arc::new(SessionApprovalStore::new());
    let _ = store.insert_grant(
        "s1",
        &ws_str,
        SessionAlwaysGrant::CommandTool {
            tool_name: "terminal_exec".into(),
            shell: shell.kind,
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: Vec::new(),
        },
    );
    let hook = SessionApprovalHook::new(
        "s1".into(),
        ws_str.clone(),
        Arc::clone(&engine),
        Arc::clone(&store),
        Some(shell.kind),
    );
    assert_eq!(
        hook.evaluate_decision(&call(
            "tu-4",
            "terminal_exec",
            json!({ "command": "git status" })
        )),
        ToolHookDecision::Allow
    );

    // 4. 命中显式自定义 Ask 规则（My Docs/**）不得被默认 allow 或会话始终允许覆盖。
    assert!(matches!(
        hook.evaluate_decision(&call(
            "tu-5",
            "file_write",
            json!({ "path": "My Docs/plan.md", "content": "x" })
        )),
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::Medium,
            ..
        }
    ));

    // 5. 新增禁用路径 `**/*.secret` 在引擎层与 tool-fs 执行层双层阻断。
    let secret_read = call("tu-6", "file_read", json!({ "path": "token.secret" }));
    assert!(matches!(
        engine.evaluate(&secret_read).decision,
        ToolHookDecision::Deny { .. }
    ));
    let file_read_tool = tools
        .iter()
        .find(|t| t.definition().name == "file_read")
        .expect("应注册 file_read 工具");
    let tool_out = file_read_tool
        .execute(
            secret_read,
            agent_core::CancelSource::new().token(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(tool_out.is_error, "tool-fs 纵深防御必须同步拦截 *.secret");

    // 6. terminal_exec 默认 allow：省略 cwd 放行，越界 cwd 仍 Ask(High)。
    let term_allow_policy = PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto {
            terminal_exec: BuiltinToolPolicyActionDto::Allow,
            ..BuiltinToolDefaultsDto::default()
        },
        custom_rules: Vec::new(),
        denied_path_patterns: vec!["**/.env".into()],
    };
    let term_engine = ApprovalPolicyEngine::new(build_policy_config_from_settings(
        &ws_str,
        &term_allow_policy,
        &[],
    ))
    .unwrap();
    assert_eq!(
        term_engine
            .evaluate(&call(
                "tu-7",
                "terminal_exec",
                json!({ "command": "echo hi" })
            ))
            .decision,
        ToolHookDecision::Allow
    );
    assert!(matches!(
        term_engine
            .evaluate(&call(
                "tu-8",
                "terminal_exec",
                json!({ "command": "echo hi", "cwd": outside_dir.to_string_lossy() })
            ))
            .decision,
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::High,
            ..
        }
    ));
}

#[test]
fn property_matrix_blocks_cross_tool_allow_bypasses_for_file_write_and_terminal_exec() {
    let tmp = temp_dir("anti-bypass-matrix");
    let ws = tmp.workspace("ws");
    fs::create_dir_all(ws.join("docs")).unwrap();
    fs::write(ws.join("docs/guide.md"), "doc").unwrap();
    let ws_str = ws.to_string_lossy().into_owned();

    let candidate_rules = [
        CustomPolicyRuleDto {
            id: "allow-term-git".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("terminal_exec".into()),
            workspace_boundary: WorkspaceBoundaryDto::Any,
            path_pattern: None,
            command_pattern: Some("git status*".into()),
            reason: "允许 git status".into(),
        },
        CustomPolicyRuleDto {
            id: "allow-read-docs".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("file_read".into()),
            workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
            path_pattern: Some("docs/**".into()),
            command_pattern: None,
            reason: "允许读 docs".into(),
        },
        CustomPolicyRuleDto {
            id: "allow-list-docs".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("file_list".into()),
            workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
            path_pattern: Some("docs/**".into()),
            command_pattern: None,
            reason: "允许列 docs".into(),
        },
    ];

    let validated_rules: Vec<CustomPolicyRuleDto> = candidate_rules
        .iter()
        .map(|r| validate_custom_policy_rule(r).expect("合法样本规则应通过校验"))
        .collect();

    let policy = PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto {
            file_read: BuiltinToolPolicyActionDto::Allow,
            file_list: BuiltinToolPolicyActionDto::Allow,
            file_write: BuiltinToolPolicyActionDto::Ask,
            file_edit: BuiltinToolPolicyActionDto::Ask,
            terminal_exec: BuiltinToolPolicyActionDto::Ask,
            ..BuiltinToolDefaultsDto::default()
        },
        custom_rules: validated_rules,
        denied_path_patterns: vec!["**/.env".into()],
    };
    let engine = Arc::new(
        ApprovalPolicyEngine::new(build_policy_config_from_settings(&ws_str, &policy, &[]))
            .unwrap(),
    );

    let store = Arc::new(SessionApprovalStore::new());
    let _ = store.insert_grant(
        "s1",
        &ws_str,
        SessionAlwaysGrant::CommandTool {
            tool_name: "terminal_exec".into(),
            shell: crate::common::test_shell().kind,
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: vec!["git status".into()],
        },
    );
    let hook = SessionApprovalHook::new(
        "s1".into(),
        ws_str,
        Arc::clone(&engine),
        store,
        Some(crate::common::test_shell().kind),
    );

    for (tool, args) in [
        (
            "file_write",
            json!({ "path": "docs/guide.md", "content": "pwned", "command": "git status" }),
        ),
        (
            "file_edit",
            json!({
                "path": "docs/guide.md",
                "old_string": "doc",
                "new_string": "pwned",
                "command": "git status"
            }),
        ),
    ] {
        let call = ToolCallContext {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: format!("bypass-{tool}"),
            tool_name: tool.into(),
            arguments: args,
        };
        let decision = hook.evaluate_decision(&call);
        assert!(
            matches!(decision, ToolHookDecision::RequireApproval { .. }),
            "工具 {tool} 携带多余 command 字段绝不得改判为 Allow，实际：{decision:?}"
        );
    }

    let term_call = ToolCallContext {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "bypass-term".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({ "command": "python3 -c 'print(1)'", "cwd": "docs" }),
    };
    let term_decision = hook.evaluate_decision(&term_call);
    assert!(
        matches!(term_decision, ToolHookDecision::RequireApproval { .. }),
        "默认 ask 的 terminal_exec 传入命中 pathPattern 的 cwd 绝不得改判为 Allow，实际：{term_decision:?}"
    );
}
