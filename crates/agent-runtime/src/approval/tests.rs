#![cfg(test)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use agent_core::{
    ApprovalMode, BeforeToolCall, BoxFuture, CancelToken, CoreError, PathAccessKind,
    RememberPayload, ShellKind, Tool, ToolCallContext, ToolCapability, ToolDefinition,
    ToolHookDecision, ToolOutput, ToolProgress, ToolResultContent, read_unpoisoned,
    write_unpoisoned,
};
use approval_policy::{ApprovalPolicyEngine, PolicyConfig};
use serde_json::json;
use tool_fs::{TOOL_EDIT, TOOL_READ, TOOL_WRITE};
use tool_terminal::{TOOL_EXEC, TOOL_TERMINALS};

use crate::policy_config::{PersistentPolicyConfig, normalize_trust_path_key};
use crate::test_support::test_shell;

use super::{
    RuntimeTrustView, SessionTrust, WorkspaceRuntimeServices,
    build_tools_and_engine_with_runtime_services, build_workspace_tools_and_engine,
};

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "zach-agent-approval-unit-{tag}-{}-{id}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("创建临时测试目录失败");
    dir
}

struct MockExternalTool {
    name: &'static str,
    cap: ToolCapability,
}

impl Tool for MockExternalTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.to_owned(),
            description: "external mock tool".to_owned(),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn capability(&self) -> ToolCapability {
        self.cap
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(async {
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text("ok".to_owned())],
                is_error: false,
                display_text: None,
            })
        })
    }
}

#[test]
fn unbound_workspace_exposes_only_terminals_and_external_tools_without_fs_or_exec() {
    let dir = temp_dir("unbound-tools");
    let pty = Arc::new(terminal_pty::PtyManager::new());
    let extra: Arc<dyn Tool> = Arc::new(MockExternalTool {
        name: "custom_fetch",
        cap: ToolCapability::ExternalAction,
    });
    let policy = PersistentPolicyConfig::default();
    let policy_arc = Arc::new(RwLock::new(policy.clone()));
    let trust = Arc::new(RuntimeTrustView::new(
        "s-unbound".into(),
        None,
        None,
        Arc::new(SessionTrust::new()),
        policy_arc,
    ));

    let (tools, engine) = build_tools_and_engine_with_runtime_services(
        None,
        ApprovalMode::AutoEdit,
        &policy,
        trust,
        &[extra],
        Some(&test_shell()),
        WorkspaceRuntimeServices {
            pty_manager: Some(pty),
            ..WorkspaceRuntimeServices::default()
        },
    )
    .expect("未绑定工作区工具装配应成功");

    let names: Vec<String> = tools.iter().map(|t| t.definition().name).collect();
    assert!(names.contains(&TOOL_TERMINALS.to_owned()));
    assert!(names.contains(&"custom_fetch".to_owned()));
    assert!(!names.contains(&TOOL_READ.to_owned()));
    assert!(!names.contains(&TOOL_WRITE.to_owned()));
    assert!(!names.contains(&TOOL_EDIT.to_owned()));
    assert!(!names.contains(&TOOL_EXEC.to_owned()));

    // terminals 只读放行；未知外部工具在 auto_edit 下默认 RequireApproval + RememberPayload::Tool。
    let dec_term = engine.evaluate(&BeforeToolCall {
        session_id: "s-unbound",
        step_index: 0,
        tool_use_id: "c1",
        tool_name: TOOL_TERMINALS,
        capability: ToolCapability::ReadOnly,
        arguments: &json!({}),
        paths: Vec::new(),
        command: None,
    });
    assert_eq!(dec_term, ToolHookDecision::Allow);

    let dec_ext = engine.evaluate(&BeforeToolCall {
        session_id: "s-unbound",
        step_index: 0,
        tool_use_id: "c2",
        tool_name: "custom_fetch",
        capability: ToolCapability::ExternalAction,
        arguments: &json!({}),
        paths: Vec::new(),
        command: None,
    });
    assert!(
        matches!(dec_ext, ToolHookDecision::RequireApproval(ref p) if !p.remember_options.is_empty())
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn runtime_trust_view_makes_in_turn_session_and_workspace_grants_immediately_visible() {
    let base = temp_dir("live-trust");
    let ws = base.join("ws");
    let ext = base.join("ext");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&ext).unwrap();
    let ws_norm = normalize_trust_path_key(&ws.to_string_lossy()).unwrap();

    let session_trust = Arc::new(SessionTrust::new());
    let policy_arc = Arc::new(RwLock::new(PersistentPolicyConfig::default()));
    let view = Arc::new(RuntimeTrustView::new(
        "s-live".into(),
        Some(ws_norm.clone()),
        Some(test_shell().kind),
        Arc::clone(&session_trust),
        Arc::clone(&policy_arc),
    ));

    let policy_snapshot = read_unpoisoned(&policy_arc).clone();
    let engine = ApprovalPolicyEngine::new(
        PolicyConfig::new(Some(&ws))
            .with_mode(ApprovalMode::AutoEdit)
            .with_shell_kind(Some(test_shell().kind))
            .with_protected_paths(policy_snapshot.protected_paths.clone())
            .with_trust(view),
    )
    .unwrap();

    let call_cmd = BeforeToolCall {
        session_id: "s-live",
        step_index: 0,
        tool_use_id: "c1",
        tool_name: TOOL_EXEC,
        capability: ToolCapability::ShellExec,
        arguments: &json!({ "command": "cargo test" }),
        paths: Vec::new(),
        command: Some("cargo test".into()),
    };
    let ToolHookDecision::RequireApproval(prompt_cmd) = engine.evaluate(&call_cmd) else {
        panic!("初次 cargo test 应要求审批");
    };
    assert_eq!(prompt_cmd.remember_options.len(), 1);

    // 同轮写入 SessionTrust，无需重建 engine 即可在下一次评估立即 Allow。
    let _delta = session_trust
        .apply_remember_payload(
            "s-live",
            Some(&ws_norm),
            Some(test_shell().kind),
            &policy_snapshot.protected_paths,
            &prompt_cmd.remember_options[0].payload,
        )
        .unwrap();
    assert_eq!(engine.evaluate(&call_cmd), ToolHookDecision::Allow);

    // 切 Shell 或清 SessionTrust 后失效；再写入 WorkspaceTrust 同样无需重建 engine 即刻生效。
    session_trust.clear_all();
    assert!(matches!(
        engine.evaluate(&call_cmd),
        ToolHookDecision::RequireApproval(_)
    ));

    // 再测工作区外读/写分权经 WorkspaceTrust 动态写入并实时生效。
    let ext_file = ext.join("note.txt");
    fs::write(&ext_file, "hi").unwrap();
    {
        let mut guard = write_unpoisoned(&policy_arc);
        guard
            .apply_remember_payload(
                &ws_norm,
                &RememberPayload::ExternalDirectory {
                    canonical_dir: ext.clone(),
                    access: PathAccessKind::Read,
                },
            )
            .unwrap();
    }
    let ext_str = ext_file.to_string_lossy().into_owned();
    let call_read_ext = BeforeToolCall {
        session_id: "s-live",
        step_index: 1,
        tool_use_id: "c2",
        tool_name: TOOL_READ,
        capability: ToolCapability::ReadOnly,
        arguments: &json!({ "path": ext_str }),
        paths: vec![agent_core::ExtractedPathArg {
            raw_path: ext_file.to_string_lossy().into_owned(),
            access: PathAccessKind::Read,
        }],
        command: None,
    };
    assert_eq!(engine.evaluate(&call_read_ext), ToolHookDecision::Allow);

    let call_write_ext = BeforeToolCall {
        session_id: "s-live",
        step_index: 2,
        tool_use_id: "c3",
        tool_name: TOOL_WRITE,
        capability: ToolCapability::WorkspaceWrite,
        arguments: &json!({ "path": ext_str }),
        paths: vec![agent_core::ExtractedPathArg {
            raw_path: ext_file.to_string_lossy().into_owned(),
            access: PathAccessKind::Write,
        }],
        command: None,
    };
    assert!(matches!(
        engine.evaluate(&call_write_ext),
        ToolHookDecision::RequireApproval(_)
    ));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn session_trust_rejects_mismatched_shell_or_forbidden_directories_and_rolls_back() {
    let dir = temp_dir("session-trust-rb");
    let sub = dir.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let protected = vec!["**/.env".to_owned()];

    let trust = SessionTrust::new();
    let bad_shell = trust.apply_remember_payload(
        "s1",
        None,
        Some(ShellKind::Pwsh),
        &protected,
        &RememberPayload::CommandPrefix {
            shell: ShellKind::Bash,
            prefix: vec!["cargo".to_owned(), "test".to_owned()],
        },
    );
    assert!(bad_shell.is_err());

    let env_dir = dir.join(".env");
    fs::create_dir_all(&env_dir).unwrap();
    let bad_dir = trust.apply_remember_payload(
        "s1",
        None,
        None,
        &protected,
        &RememberPayload::ExternalDirectory {
            canonical_dir: env_dir,
            access: PathAccessKind::Read,
        },
    );
    assert!(bad_dir.is_err());

    let delta = trust
        .apply_remember_payload(
            "s1",
            None,
            Some(ShellKind::Bash),
            &protected,
            &RememberPayload::ExternalDirectory {
                canonical_dir: sub.clone(),
                access: PathAccessKind::Write,
            },
        )
        .unwrap();
    assert!(trust.has_any_for_session("s1"));
    trust.rollback(delta);
    assert!(!trust.has_any_for_session("s1"));

    // 验证 build_workspace_tools_and_engine 便捷工厂可用且未绑定外路径规则保持默认 Ask。
    let (_tools, engine) = build_workspace_tools_and_engine(
        &dir.to_string_lossy(),
        ApprovalMode::AutoEdit,
        Some(&test_shell()),
    )
    .unwrap();
    assert_eq!(engine.mode(), ApprovalMode::AutoEdit);

    let _ = fs::remove_dir_all(&dir);
}
