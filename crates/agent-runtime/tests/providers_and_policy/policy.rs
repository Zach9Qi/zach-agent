use std::fs;
use std::sync::{Arc, RwLock};

use agent_core::{
    ApprovalMode, BeforeToolCall, ExtractedPathArg, PathAccessKind, RememberPayload, ShellKind,
    ToolCapability, ToolHookDecision, write_unpoisoned,
};
use agent_runtime::{
    ChatRuntime, DEFAULT_PROTECTED_PATHS, IpcErrorCode, PersistentPolicyConfig,
    RevokeTrustTargetDto, RevokeWorkspaceTrustInput, RuntimeTrustView, SaveSecurityPolicyInput,
    SessionTrust, SetWorkspaceContentTrustInput, WorkspaceContentTrustDto,
    WorkspaceRuntimeServices, build_policy_config, build_tools_and_engine_with_runtime_services,
    normalize_trust_path_key,
};
use approval_policy::ApprovalPolicyEngine;
use serde_json::{Value, json};

use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::temp_dir;

fn sample_security_policy_input() -> SaveSecurityPolicyInput {
    SaveSecurityPolicyInput {
        default_mode: ApprovalMode::ReadOnly,
        protected_paths: vec!["**/.env".into(), "**/*.secret".into()],
    }
}

#[tokio::test]
async fn persistent_policy_persists_mode_paths_clears_session_trust_and_preserves_workspace_trust()
{
    let tmp = temp_dir("policy-persist-reload");
    let ws = tmp.workspace("repo");
    let ws_norm = normalize_trust_path_key(&ws.to_string_lossy()).unwrap();

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t024-policy",
        driver,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .unwrap()
        .with_policy_path(tmp.policy_path());

    assert_eq!(
        runtime.get_security_policy().default_mode,
        ApprovalMode::AutoEdit
    );
    assert_eq!(
        runtime.get_security_policy().default_protected_paths.len(),
        DEFAULT_PROTECTED_PATHS.len()
    );

    // 写入一条会话级记忆，验证 save_security_policy 保存后立即清空 SessionTrust。
    let _ = runtime
        .session_trust()
        .apply_remember_payload(
            "sess-1",
            Some(&ws_norm),
            Some(ShellKind::Bash),
            &[],
            &RememberPayload::Tool {
                tool_name: "custom_fetch".into(),
            },
        )
        .unwrap();
    assert!(runtime.session_trust().has_any_for_session("sess-1"));

    // 反向契约：save_security_policy 严禁携带 workspaceTrust 或旧字段。
    let reject_trust = serde_json::from_value::<SaveSecurityPolicyInput>(json!({
        "defaultMode": "auto_edit",
        "protectedPaths": ["**/.env"],
        "workspaceTrust": {}
    }));
    assert!(reject_trust.is_err());

    let saved_dto = runtime
        .save_security_policy(sample_security_policy_input())
        .await
        .unwrap();
    assert_eq!(saved_dto.default_mode, ApprovalMode::ReadOnly);
    assert_eq!(saved_dto.protected_paths, vec!["**/.env", "**/*.secret"]);
    assert!(
        !runtime.session_trust().has_any_for_session("sess-1"),
        "保存策略后必须立即清空全部会话内存信任缓存"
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

    // 撤销不存在的工作区键应幂等返回当前策略；合法键应按 workspace_roots_equivalent 收缩。
    let noop_revoke = reloaded
        .revoke_workspace_trust(RevokeWorkspaceTrustInput {
            workspace_key: ws_norm,
            target: RevokeTrustTargetDto::All,
        })
        .await
        .unwrap();
    assert_eq!(noop_revoke, saved_dto);
}

#[tokio::test]
async fn persistent_policy_enforces_modes_protected_paths_and_runtime_trust() {
    let tmp = temp_dir("policy-enforce");
    let ws = tmp.workspace("repo");
    let outside_dir = tmp.workspace("outside");
    fs::write(ws.join("a.txt"), "hello").unwrap();
    fs::write(ws.join("token.secret"), "top-secret").unwrap();
    fs::write(outside_dir.join("out.txt"), "outside").unwrap();
    let ws_str = normalize_trust_path_key(&ws.to_string_lossy()).unwrap();

    let policy = PersistentPolicyConfig {
        default_mode: ApprovalMode::AutoEdit,
        protected_paths: vec!["**/.env".into(), "**/*.secret".into()],
        ..PersistentPolicyConfig::default()
    };
    let policy_arc = Arc::new(RwLock::new(policy.clone()));
    let session_trust = Arc::new(SessionTrust::new());
    let shell = crate::common::test_shell();
    let trust = Arc::new(RuntimeTrustView::new(
        "s1".into(),
        Some(ws_str.clone()),
        Some(shell.kind),
        Arc::clone(&session_trust),
        Arc::clone(&policy_arc),
    ));
    let (tools, engine) = build_tools_and_engine_with_runtime_services(
        Some(&ws_str),
        ApprovalMode::AutoEdit,
        &policy,
        trust,
        &[],
        Some(&shell),
        WorkspaceRuntimeServices::default(),
    )
    .expect("构建工作区工具与策略引擎失败");

    let write_args = json!({ "path": "notes.txt", "content": "ok" });
    assert_eq!(
        engine.evaluate(&BeforeToolCall {
            session_id: "s1",
            step_index: 0,
            tool_use_id: "tu-1",
            tool_name: "write",
            capability: ToolCapability::WorkspaceWrite,
            paths: vec![ExtractedPathArg {
                raw_path: "notes.txt".into(),
                access: PathAccessKind::Write,
            }],
            command: None,
            arguments: &write_args,
        }),
        ToolHookDecision::Allow
    );

    let ext_path = outside_dir.join("out.txt").to_string_lossy().into_owned();
    let ext_args = json!({ "path": ext_path, "content": "nope" });
    let ext_dec = engine.evaluate(&BeforeToolCall {
        session_id: "s1",
        step_index: 0,
        tool_use_id: "tu-2",
        tool_name: "write",
        capability: ToolCapability::WorkspaceWrite,
        paths: vec![ExtractedPathArg {
            raw_path: ext_path,
            access: PathAccessKind::Write,
        }],
        command: None,
        arguments: &ext_args,
    });
    assert!(
        matches!(ext_dec, ToolHookDecision::RequireApproval(ref p) if !p.remember_options.is_empty())
    );

    // 只读命令内置白名单自动放行；非常规命令需确认，经 SessionTrust 记住后同引擎实例立即可放行。
    let ro_args = json!({ "command": "git status" });
    assert_eq!(
        engine.evaluate(&BeforeToolCall {
            session_id: "s1",
            step_index: 0,
            tool_use_id: "tu-3",
            tool_name: "exec",
            capability: ToolCapability::ShellExec,
            paths: Vec::new(),
            command: Some("git status".into()),
            arguments: &ro_args,
        }),
        ToolHookDecision::Allow
    );

    let cmd_args = json!({ "command": "cargo test" });
    let cmd_call = BeforeToolCall {
        session_id: "s1",
        step_index: 0,
        tool_use_id: "tu-4",
        tool_name: "exec",
        capability: ToolCapability::ShellExec,
        paths: Vec::new(),
        command: Some("cargo test".into()),
        arguments: &cmd_args,
    };
    let ToolHookDecision::RequireApproval(cmd_prompt) = engine.evaluate(&cmd_call) else {
        panic!("AutoEdit 下 cargo test 初次应要求确认");
    };
    session_trust
        .apply_remember_payload(
            "s1",
            Some(&ws_str),
            Some(shell.kind),
            &policy.protected_paths,
            &cmd_prompt.remember_options[0].payload,
        )
        .unwrap();
    assert_eq!(engine.evaluate(&cmd_call), ToolHookDecision::Allow);

    // 禁用路径 `**/*.secret` 在引擎层与 tool-fs 执行层双层阻断（即便存入 WorkspaceTrust 也不得放行）。
    let secret_args = json!({ "path": "token.secret" });
    let secret_deny = engine.evaluate(&BeforeToolCall {
        session_id: "s1",
        step_index: 0,
        tool_use_id: "tu-5",
        tool_name: "read",
        capability: ToolCapability::ReadOnly,
        paths: vec![ExtractedPathArg {
            raw_path: "token.secret".into(),
            access: PathAccessKind::Read,
        }],
        command: None,
        arguments: &secret_args,
    });
    assert!(matches!(secret_deny, ToolHookDecision::Deny { .. }));

    let file_read_tool = tools
        .iter()
        .find(|t| t.definition().name == "read")
        .expect("应注册 read 工具");
    let tool_out = file_read_tool
        .execute(
            agent_core::ToolCallContext {
                session_id: "s1".into(),
                step_index: 0,
                tool_use_id: "tu-5".into(),
                tool_name: "read".into(),
                arguments: secret_args,
            },
            agent_core::CancelSource::new().token(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(tool_out.is_error, "tool-fs 纵深防御必须同步拦截 *.secret");

    // 验证 read_only 模式下非 ReadOnly 能力直接 Deny（绝不降级成弹窗）。
    let ro_engine = ApprovalPolicyEngine::new(build_policy_config(
        Some(&ws_str),
        ApprovalMode::ReadOnly,
        &policy,
        Some(&shell),
        Vec::new(),
        Arc::new(RuntimeTrustView::new(
            "s1".into(),
            Some(ws_str.clone()),
            Some(shell.kind),
            session_trust,
            policy_arc,
        )),
    ))
    .unwrap();
    assert!(matches!(
        ro_engine.evaluate(&cmd_call),
        ToolHookDecision::Deny { .. }
    ));

    // 同时验证 full_auto 对安全边界外的常规 exec 放行但对 protectedPaths 仍硬 Deny。
    let full_engine = ApprovalPolicyEngine::new(build_policy_config(
        Some(&ws_str),
        ApprovalMode::FullAuto,
        &policy,
        Some(&shell),
        Vec::new(),
        Arc::new(approval_policy::NoopTrustLookup),
    ))
    .unwrap();
    assert_eq!(full_engine.evaluate(&cmd_call), ToolHookDecision::Allow);
    let secret_in_full = full_engine.evaluate(&BeforeToolCall {
        session_id: "s1",
        step_index: 0,
        tool_use_id: "tu-6",
        tool_name: "read",
        capability: ToolCapability::ReadOnly,
        paths: vec![ExtractedPathArg {
            raw_path: "token.secret".into(),
            access: PathAccessKind::Read,
        }],
        command: None,
        arguments: &Value::Null,
    });
    assert!(matches!(secret_in_full, ToolHookDecision::Deny { .. }));
}

#[test]
fn property_matrix_blocks_dangerous_args_and_cross_scope_trust_bypasses() {
    let tmp = temp_dir("anti-bypass-matrix");
    let ws = tmp.workspace("ws");
    fs::create_dir_all(ws.join("docs")).unwrap();
    let ws_str = normalize_trust_path_key(&ws.to_string_lossy()).unwrap();
    let shell = crate::common::test_shell();

    let policy_arc = Arc::new(RwLock::new(PersistentPolicyConfig::default()));
    {
        let mut p = write_unpoisoned(&policy_arc);
        p.apply_remember_payload(
            &ws_str,
            &RememberPayload::CommandPrefix {
                shell: shell.kind,
                prefix: vec!["cargo".to_owned(), "test".to_owned()],
            },
        )
        .unwrap();
    }
    let trust = Arc::new(RuntimeTrustView::new(
        "s1".into(),
        Some(ws_str.clone()),
        Some(shell.kind),
        Arc::new(SessionTrust::new()),
        Arc::clone(&policy_arc),
    ));
    let policy = PersistentPolicyConfig::default();
    let engine = ApprovalPolicyEngine::new(build_policy_config(
        Some(&ws_str),
        ApprovalMode::AutoEdit,
        &policy,
        Some(&shell),
        Vec::new(),
        trust,
    ))
    .unwrap();

    // 已记住 cargo test 不得放行 cargo test --config /tmp/x 或 shell 重定向。
    for risky_cmd in [
        "cargo test --config /tmp/override.toml",
        "cargo test --manifest-path ../Cargo.toml",
        "cargo test > .env",
    ] {
        let dec = engine.evaluate(&BeforeToolCall {
            session_id: "s1",
            step_index: 0,
            tool_use_id: "tu-risk",
            tool_name: "exec",
            capability: ToolCapability::ShellExec,
            paths: Vec::new(),
            command: Some(risky_cmd.to_owned()),
            arguments: &json!({ "command": risky_cmd }),
        });
        assert!(
            matches!(dec, ToolHookDecision::RequireApproval(ref p) if p.remember_options.is_empty()),
            "危险参数或重定向必须拦截且不提供记住选项：{risky_cmd} => {dec:?}"
        );
    }

    // 外部工具默认 ExternalAction，不得被工作区内的 cargo test 命令授权顺带放行。
    let ext = engine.evaluate(&BeforeToolCall {
        session_id: "s1",
        step_index: 0,
        tool_use_id: "tu-ext",
        tool_name: "custom_http",
        capability: ToolCapability::ExternalAction,
        paths: Vec::new(),
        command: None,
        arguments: &json!({}),
    });
    assert!(matches!(ext, ToolHookDecision::RequireApproval(_)));
}

#[tokio::test]
async fn save_security_policy_prunes_newly_forbidden_extra_dirs_and_load_isolates_corrupt_entries()
{
    let tmp = temp_dir("policy-prune-and-isolate");
    let ws = tmp.workspace("repo");
    let secret_ext = tmp.workspace("secrets_cache");
    let safe_ext = tmp.workspace("shared_docs");
    let ws_norm = normalize_trust_path_key(&ws.to_string_lossy()).unwrap();
    let secret_norm = normalize_trust_path_key(&secret_ext.to_string_lossy()).unwrap();
    let safe_norm = normalize_trust_path_key(&safe_ext.to_string_lossy()).unwrap();
    let shell = crate::common::test_shell();

    // 1. 预置已有 extraDirs（safe_ext + secret_ext）与 commandPrefixes；
    //    用户收紧 protectedPaths 新增 **/secrets_cache/** 时不得被既有 extraDirs 阻断保存，而是自动裁剪重叠项。
    let initial = PersistentPolicyConfig {
        default_mode: ApprovalMode::AutoEdit,
        protected_paths: vec!["**/.env".into()],
        workspace_trust: std::collections::BTreeMap::from([(
            ws_norm.clone(),
            agent_runtime::WorkspaceTrustEntryDto {
                command_prefixes: vec![agent_runtime::CommandPrefixRuleDto {
                    shell: shell.kind,
                    prefix: vec!["cargo".into(), "test".into()],
                }],
                extra_dirs: vec![
                    agent_runtime::WorkspaceExtraDirDto {
                        canonical_dir: secret_norm.clone(),
                        access: PathAccessKind::Read,
                    },
                    agent_runtime::WorkspaceExtraDirDto {
                        canonical_dir: safe_norm.clone(),
                        access: PathAccessKind::Read,
                    },
                ],
                allowed_tools: Vec::new(),
                content_trust: None,
            },
        )]),
    };
    agent_runtime::save_policy_config_atomic(&tmp.policy_path(), &initial).expect("预置策略失败");

    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-prune-test",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .unwrap()
        .with_policy_path(tmp.policy_path());

    let updated = runtime
        .save_security_policy(SaveSecurityPolicyInput {
            default_mode: ApprovalMode::ReadOnly,
            protected_paths: vec!["**/.env".into(), "**/secrets_cache/**".into()],
        })
        .await
        .expect("收紧 protectedPaths 时应自动裁剪冲突 extraDirs 而非阻断保存");
    assert_eq!(updated.default_mode, ApprovalMode::ReadOnly);
    let entry = updated
        .workspace_trust
        .get(&ws_norm)
        .expect("无关的 commandPrefixes 与 safe_ext 应保留");
    assert_eq!(entry.command_prefixes.len(), 1);
    assert_eq!(entry.extra_dirs.len(), 1);
    assert_eq!(entry.extra_dirs[0].canonical_dir, safe_norm);

    // 2. 磁盘 policy.json 若存在单条非法命令前缀或重叠 extraDir，load_policy_config_or_default
    //    仅隔离剔除坏条目，保留 defaultMode、自定义 protectedPaths 与其余有效工作区信任。
    let dirty_json = serde_json::json!({
        "defaultMode": "full_auto",
        "protectedPaths": ["**/.env", "**/custom.secret"],
        "workspaceTrust": {
            (ws_norm.clone()): {
                "commandPrefixes": [
                    { "shell": shell.kind, "prefix": ["sudo"] },
                    { "shell": shell.kind, "prefix": ["cargo", "check"] }
                ],
                "extraDirs": [
                    { "canonicalDir": "/", "access": "read" },
                    { "canonicalDir": safe_norm.clone(), "access": "write" }
                ],
                "allowedTools": []
            }
        }
    });
    fs::write(
        tmp.policy_path(),
        serde_json::to_vec_pretty(&dirty_json).unwrap(),
    )
    .unwrap();

    let loaded = agent_runtime::load_policy_config_or_default(&tmp.policy_path());
    assert_eq!(loaded.default_mode, ApprovalMode::FullAuto);
    assert_eq!(loaded.protected_paths, vec!["**/.env", "**/custom.secret"]);
    let sanitized = loaded
        .workspace_trust
        .get(&ws_norm)
        .expect("局部隔离损坏条目后应保留该工作区其余合法授权");
    assert_eq!(sanitized.command_prefixes.len(), 1);
    assert_eq!(sanitized.command_prefixes[0].prefix, vec!["cargo", "check"]);
    assert_eq!(sanitized.extra_dirs.len(), 1);
    assert_eq!(sanitized.extra_dirs[0].canonical_dir, safe_norm);
}

#[tokio::test]
async fn workspace_content_trust_validates_paths_merges_keys_and_never_relaxes_approvals() {
    let tmp = temp_dir("content-trust-ops");
    let ws = tmp.workspace("repo");
    let file_path = ws.join("readme.md");
    fs::write(&file_path, "hello").unwrap();
    let missing = tmp.path.join("not-existing-dir");

    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t150-trust",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .unwrap()
        .with_policy_path(tmp.policy_path());

    // 1. 拒绝相对路径、空白、控制字符、NUL、不存在路径与非目录，全部返回 INVALID_INPUT 且零写盘。
    for bad in [
        "",
        "   ",
        ".",
        "relative/dir",
        "../parent",
        "/tmp/has\0nul",
        "/tmp/has\nctrl",
        file_path.to_str().unwrap(),
        missing.to_str().unwrap(),
    ] {
        let err = runtime
            .set_workspace_content_trust(SetWorkspaceContentTrustInput {
                workspace_root: bad.to_owned(),
                decision: WorkspaceContentTrustDto::Trusted,
            })
            .await
            .expect_err(&format!("非法工作区路径 `{bad}` 必须拒绝"));
        assert_eq!(err.code, IpcErrorCode::InvalidInput, "路径：{bad}");
    }
    assert!(!tmp.policy_path().exists(), "全部失败后不得写盘");

    // 2. 合法目录规范化落盘，仅写 content_trust，不写入任何审批授权且不改变 defaultMode。
    let ws_str = ws.to_str().unwrap().to_owned();
    let trusted = runtime
        .set_workspace_content_trust(SetWorkspaceContentTrustInput {
            workspace_root: ws_str.clone(),
            decision: WorkspaceContentTrustDto::Trusted,
        })
        .await
        .unwrap();
    assert_eq!(trusted.default_mode, ApprovalMode::AutoEdit);
    assert_eq!(trusted.workspace_trust.len(), 1);
    let (stored_key, entry) = trusted.workspace_trust.iter().next().unwrap();
    assert_eq!(entry.content_trust, Some(WorkspaceContentTrustDto::Trusted));
    assert!(entry.command_prefixes.is_empty());
    assert!(entry.extra_dirs.is_empty());
    assert!(entry.allowed_tools.is_empty());

    // 3. 等价路径写法（含 `..` 或 Windows 盘符大小写/斜杠差异）复用同一键，绝不裂变重复条目。
    let alt_path = ws.join("..").join("repo");
    let switched = runtime
        .set_workspace_content_trust(SetWorkspaceContentTrustInput {
            workspace_root: alt_path.to_str().unwrap().to_owned(),
            decision: WorkspaceContentTrustDto::Untrusted,
        })
        .await
        .unwrap();
    assert_eq!(switched.workspace_trust.len(), 1);
    assert_eq!(
        switched
            .workspace_trust
            .get(stored_key)
            .unwrap()
            .content_trust,
        Some(WorkspaceContentTrustDto::Untrusted)
    );
    #[cfg(windows)]
    {
        let lowered_slash = stored_key.to_ascii_lowercase().replace('\\', "/") + "/";
        let back = runtime
            .set_workspace_content_trust(SetWorkspaceContentTrustInput {
                workspace_root: lowered_slash,
                decision: WorkspaceContentTrustDto::Trusted,
            })
            .await
            .unwrap();
        assert_eq!(back.workspace_trust.len(), 1);
        assert_eq!(
            back.workspace_trust.get(stored_key).unwrap().content_trust,
            Some(WorkspaceContentTrustDto::Trusted)
        );
    }
    #[cfg(not(windows))]
    {
        let trailing = format!("{stored_key}/");
        let back = runtime
            .set_workspace_content_trust(SetWorkspaceContentTrustInput {
                workspace_root: trailing,
                decision: WorkspaceContentTrustDto::Trusted,
            })
            .await
            .unwrap();
        assert_eq!(back.workspace_trust.len(), 1);
        assert_eq!(
            back.workspace_trust.get(stored_key).unwrap().content_trust,
            Some(WorkspaceContentTrustDto::Trusted)
        );
    }

    // 4. save_security_policy 绝不静默删除仅含 contentTrust 的条目，且拒绝伪造 workspaceTrust/contentTrust。
    for forged in [
        json!({ "defaultMode": "auto_edit", "protectedPaths": [], "workspaceTrust": {} }),
        json!({ "defaultMode": "auto_edit", "protectedPaths": [], "contentTrust": "trusted" }),
    ] {
        assert!(serde_json::from_value::<SaveSecurityPolicyInput>(forged).is_err());
    }
    let after_save = runtime
        .save_security_policy(sample_security_policy_input())
        .await
        .unwrap();
    assert_eq!(after_save.default_mode, ApprovalMode::ReadOnly);
    assert_eq!(
        after_save
            .workspace_trust
            .get(stored_key)
            .expect("save_security_policy 不得删除仅含 contentTrust 的条目")
            .content_trust,
        Some(WorkspaceContentTrustDto::Trusted)
    );

    // 5. contentTrust == Trusted 绝不放宽 ApprovalPolicyEngine 的命令审批与禁用路径护栏。
    let loaded_policy = agent_runtime::load_policy_config_or_default(&tmp.policy_path());
    assert!(loaded_policy.is_workspace_content_trusted(stored_key));
    let shell = crate::common::test_shell();
    let policy_arc = Arc::new(RwLock::new(loaded_policy.clone()));
    let trust = Arc::new(RuntimeTrustView::new(
        "s1".into(),
        Some(stored_key.clone()),
        Some(shell.kind),
        Arc::new(SessionTrust::new()),
        policy_arc,
    ));
    let engine = ApprovalPolicyEngine::new(build_policy_config(
        Some(stored_key),
        ApprovalMode::AutoEdit,
        &loaded_policy,
        Some(&shell),
        Vec::new(),
        trust,
    ))
    .unwrap();
    let cmd_args = json!({ "command": "cargo test" });
    let exec_decision = engine.evaluate(&BeforeToolCall {
        session_id: "s1",
        step_index: 0,
        tool_use_id: "tu-ct-1",
        tool_name: "exec",
        capability: ToolCapability::ShellExec,
        paths: Vec::new(),
        command: Some("cargo test".into()),
        arguments: &cmd_args,
    });
    assert!(
        matches!(exec_decision, ToolHookDecision::RequireApproval(_)),
        "contentTrust == trusted 不得绕过命令审批"
    );

    // 6. 定向撤销 content_trust 与全量撤销 All。
    let revoked_ct = runtime
        .revoke_workspace_trust(RevokeWorkspaceTrustInput {
            workspace_key: stored_key.clone(),
            target: RevokeTrustTargetDto::ContentTrust,
        })
        .await
        .unwrap();
    assert!(
        revoked_ct.workspace_trust.is_empty(),
        "仅含 contentTrust 时定向撤销应移除该空工作区键"
    );

    let re_trusted = runtime
        .set_workspace_content_trust(SetWorkspaceContentTrustInput {
            workspace_root: ws_str,
            decision: WorkspaceContentTrustDto::Untrusted,
        })
        .await
        .unwrap();
    assert_eq!(re_trusted.workspace_trust.len(), 1);
    let revoked_all = runtime
        .revoke_workspace_trust(RevokeWorkspaceTrustInput {
            workspace_key: stored_key.clone(),
            target: RevokeTrustTargetDto::All,
        })
        .await
        .unwrap();
    assert!(revoked_all.workspace_trust.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_workspace_content_trust_and_save_security_policy_serialize_via_write_lock() {
    let tmp = temp_dir("content-trust-concurrency");
    let workspaces: Vec<(String, WorkspaceContentTrustDto)> = (0..8)
        .map(|idx| {
            let dir = tmp.workspace(&format!("ws-{idx}"));
            let decision = if idx % 2 == 0 {
                WorkspaceContentTrustDto::Trusted
            } else {
                WorkspaceContentTrustDto::Untrusted
            };
            (dir.to_string_lossy().into_owned(), decision)
        })
        .collect();

    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t150-concurrent-lock",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_policy_path(tmp.policy_path()),
    );

    let mut handles = Vec::new();
    for (ws_root, decision) in workspaces.clone() {
        let rt = Arc::clone(&runtime);
        handles.push(tokio::spawn(async move {
            rt.set_workspace_content_trust(SetWorkspaceContentTrustInput {
                workspace_root: ws_root,
                decision,
            })
            .await
            .map(|_| ())
        }));
    }
    for _ in 0..4 {
        let rt = Arc::clone(&runtime);
        handles.push(tokio::spawn(async move {
            rt.save_security_policy(SaveSecurityPolicyInput {
                default_mode: ApprovalMode::ReadOnly,
                protected_paths: vec!["**/.env".into(), "**/*.concurrent-secret".into()],
            })
            .await
            .map(|_| ())
        }));
    }

    for handle in handles {
        handle.await.unwrap().unwrap();
    }

    let mem_policy = runtime.get_security_policy();
    let disk_policy = agent_runtime::load_policy_config_or_default(&tmp.policy_path());
    assert_eq!(mem_policy.default_mode, ApprovalMode::ReadOnly);
    assert_eq!(disk_policy.default_mode, ApprovalMode::ReadOnly);
    assert_eq!(
        disk_policy.protected_paths,
        vec!["**/.env", "**/*.concurrent-secret"]
    );
    assert_eq!(mem_policy.workspace_trust.len(), workspaces.len());
    assert_eq!(disk_policy.workspace_trust.len(), workspaces.len());

    for (ws_root, expected_decision) in &workspaces {
        // Windows CI 的 temp_dir 可能返回 8.3 短路径（如 RUNNER~1），落盘键经 canonicalize 展开为完整路径；
        // 运行时查询统一使用规范化后的 workspace_root。
        let canonical_ws =
            agent_runtime::validate_and_canonicalize_workspace_root(ws_root).unwrap();
        let entry = disk_policy
            .find_workspace_trust(&canonical_ws)
            .expect("并发写锁后不得丢失任何工作区的 contentTrust 条目");
        assert_eq!(entry.content_trust, Some(*expected_decision));
        assert_eq!(
            disk_policy.is_workspace_content_trusted(&canonical_ws),
            *expected_decision == WorkspaceContentTrustDto::Trusted
        );
    }
}
