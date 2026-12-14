use std::fs;
use std::path::Path;

use agent_core::{ApprovalMode, PathAccessKind, RememberPayload, ShellKind};
use workspace_sandbox::strip_display_path;

use runtime_dto::{
    CommandPrefixRuleDto, RevokeTrustTargetDto, RevokeWorkspaceTrustInput, SaveSecurityPolicyInput,
    WorkspaceContentTrustDto, WorkspaceExtraDirDto, WorkspaceTrustEntryDto,
};

use super::*;

#[test]
fn default_policy_matches_adr_0028_defaults() {
    let cfg = PersistentPolicyConfig::default();
    assert_eq!(cfg.default_mode, ApprovalMode::AutoEdit);
    assert_eq!(cfg.protected_paths.len(), DEFAULT_PROTECTED_PATHS.len());
    assert!(cfg.workspace_trust.is_empty());
    let dto = cfg.to_dto();
    assert_eq!(dto.default_mode, ApprovalMode::AutoEdit);
    assert_eq!(dto.protected_paths, dto.default_protected_paths);
}

#[test]
fn save_security_policy_input_rejects_workspace_trust_and_unknown_fields() {
    let with_trust = serde_json::json!({
        "defaultMode": "auto_edit",
        "protectedPaths": ["**/.env"],
        "workspaceTrust": {}
    });
    assert!(serde_json::from_value::<SaveSecurityPolicyInput>(with_trust).is_err());

    let with_legacy = serde_json::json!({
        "defaultMode": "auto_edit",
        "protectedPaths": ["**/.env"],
        "enableHighRiskCommandBaseline": false
    });
    assert!(serde_json::from_value::<SaveSecurityPolicyInput>(with_legacy).is_err());
}

#[test]
fn merges_equivalent_windows_keys_and_upgrades_read_to_write_only() {
    let tmp = std::env::temp_dir().join(format!("zach-pol-test-{}", std::process::id()));
    fs::create_dir_all(&tmp).unwrap();
    let ext = tmp.join("ext");
    fs::create_dir_all(&ext).unwrap();
    let ext_str = strip_display_path(&ext).to_string_lossy().into_owned();

    let mut raw = PersistentPolicyConfig::default();
    raw.workspace_trust.insert(
        r"C:\Users\Dev\Repo\".to_owned(),
        WorkspaceTrustEntryDto {
            command_prefixes: vec![CommandPrefixRuleDto {
                shell: ShellKind::Pwsh,
                prefix: vec!["cargo".to_owned(), "test".to_owned()],
            }],
            extra_dirs: vec![WorkspaceExtraDirDto {
                canonical_dir: ext_str.clone(),
                access: PathAccessKind::Write,
            }],
            allowed_tools: vec!["custom_fetch".to_owned()],
            content_trust: Some(WorkspaceContentTrustDto::Trusted),
        },
    );
    raw.workspace_trust.insert(
        r"c:\users\dev\repo".to_owned(),
        WorkspaceTrustEntryDto {
            command_prefixes: vec![CommandPrefixRuleDto {
                shell: ShellKind::Pwsh,
                prefix: vec!["cargo".to_owned(), "test".to_owned()],
            }],
            extra_dirs: vec![WorkspaceExtraDirDto {
                canonical_dir: ext_str.clone(),
                access: PathAccessKind::Read,
            }],
            allowed_tools: vec![],
            content_trust: Some(WorkspaceContentTrustDto::Untrusted),
        },
    );

    let validated = validate_persistent_policy_config(&raw).expect("应当成功合并");
    assert_eq!(validated.workspace_trust.len(), 1);
    let entry = validated.workspace_trust.values().next().unwrap();
    assert_eq!(entry.command_prefixes.len(), 1);
    assert_eq!(entry.extra_dirs.len(), 1);
    assert_eq!(entry.extra_dirs[0].access, PathAccessKind::Write);
    assert_eq!(entry.allowed_tools, vec!["custom_fetch"]);
    assert_eq!(
        entry.content_trust,
        Some(WorkspaceContentTrustDto::Untrusted),
        "等价键冲突时必须按 fail-closed 保留 Untrusted"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn apply_remember_and_exact_rollback_preserves_existing_and_upgrades() {
    let tmp = std::env::temp_dir().join(format!("zach-pol-rb-{}", std::process::id()));
    let ws = tmp.join("ws");
    let ext = tmp.join("ext");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&ext).unwrap();
    let ws_str = strip_display_path(&ws).to_string_lossy().into_owned();

    let mut cfg = PersistentPolicyConfig::default();
    let delta_read = cfg
        .apply_remember_payload(
            &ws_str,
            &RememberPayload::ExternalDirectory {
                canonical_dir: ext.clone(),
                access: PathAccessKind::Read,
            },
        )
        .unwrap();
    assert!(matches!(
        delta_read,
        WorkspaceTrustDelta::InsertedExtraDir { .. }
    ));
    let delta_dup = cfg
        .apply_remember_payload(
            &ws_str,
            &RememberPayload::ExternalDirectory {
                canonical_dir: ext.clone(),
                access: PathAccessKind::Read,
            },
        )
        .unwrap();
    assert_eq!(delta_dup, WorkspaceTrustDelta::Noop);

    let delta_upgrade = cfg
        .apply_remember_payload(
            &ws_str,
            &RememberPayload::ExternalDirectory {
                canonical_dir: ext.clone(),
                access: PathAccessKind::Write,
            },
        )
        .unwrap();
    assert!(matches!(
        delta_upgrade,
        WorkspaceTrustDelta::UpgradedExtraDirToWrite { .. }
    ));
    assert_eq!(
        cfg.find_workspace_trust(&ws_str).unwrap().extra_dirs[0].access,
        PathAccessKind::Write
    );

    // 回滚升级：退回 Read 而非误删原有条目。
    cfg.rollback_remember_delta(delta_upgrade);
    assert_eq!(
        cfg.find_workspace_trust(&ws_str).unwrap().extra_dirs[0].access,
        PathAccessKind::Read
    );

    // 回滚无新增：零变更。
    cfg.rollback_remember_delta(delta_dup);
    assert_eq!(
        cfg.find_workspace_trust(&ws_str).unwrap().extra_dirs.len(),
        1
    );

    // 回滚首次插入：精确清空并剪除空工作区键。
    cfg.rollback_remember_delta(delta_read);
    assert!(cfg.workspace_trust.is_empty());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn revoke_workspace_trust_supports_all_and_targeted_items() {
    let revoke_wire = serde_json::json!({
        "workspaceKey": r"C:\repo",
        "target": { "kind": "command_prefix", "shell": "pwsh", "prefix": ["cargo", "test"] }
    });
    let parsed: RevokeWorkspaceTrustInput = serde_json::from_value(revoke_wire).unwrap();
    assert_eq!(parsed.workspace_key, r"C:\repo");

    let mut cfg = PersistentPolicyConfig::default();
    cfg.workspace_trust.insert(
        r"C:\Repo".to_owned(),
        WorkspaceTrustEntryDto {
            command_prefixes: vec![CommandPrefixRuleDto {
                shell: ShellKind::Pwsh,
                prefix: vec!["cargo".to_owned(), "test".to_owned()],
            }],
            extra_dirs: vec![],
            allowed_tools: vec!["custom_fetch".to_owned()],
            content_trust: None,
        },
    );
    let changed = cfg
        .revoke_workspace_trust(r"c:\repo", &parsed.target)
        .unwrap();
    assert!(changed);
    assert_eq!(
        cfg.find_workspace_trust(r"C:\Repo").unwrap().allowed_tools,
        vec!["custom_fetch"]
    );

    let cleared = cfg
        .revoke_workspace_trust(r"C:\Repo", &RevokeTrustTargetDto::All)
        .unwrap();
    assert!(cleared);
    assert!(cfg.workspace_trust.is_empty());
}

#[test]
fn rejects_forbidden_dirs_and_dangerous_command_prefixes() {
    let mut cfg = PersistentPolicyConfig::default();
    let err_dir = cfg.apply_remember_payload(
        r"C:\repo",
        &RememberPayload::ExternalDirectory {
            canonical_dir: Path::new(r"C:\").to_path_buf(),
            access: PathAccessKind::Read,
        },
    );
    assert!(err_dir.is_err());

    for bad in [
        vec!["bash".to_owned()],
        vec!["sudo".to_owned()],
        vec!["git".to_owned()],
        vec!["rm".to_owned()],
        vec!["git".to_owned(), "-c".to_owned()],
    ] {
        let err_cmd = cfg.apply_remember_payload(
            r"C:\repo",
            &RememberPayload::CommandPrefix {
                shell: ShellKind::Bash,
                prefix: bad,
            },
        );
        assert!(err_cmd.is_err());
    }
}

#[test]
fn content_trust_merge_precedence_prune_preservation_and_targeted_revoke() {
    // 1. 等价键合并顺序无关：Untrusted > Trusted > None
    for (first, second, expected) in [
        (
            Some(WorkspaceContentTrustDto::Trusted),
            Some(WorkspaceContentTrustDto::Untrusted),
            Some(WorkspaceContentTrustDto::Untrusted),
        ),
        (
            Some(WorkspaceContentTrustDto::Untrusted),
            Some(WorkspaceContentTrustDto::Trusted),
            Some(WorkspaceContentTrustDto::Untrusted),
        ),
        (
            None,
            Some(WorkspaceContentTrustDto::Trusted),
            Some(WorkspaceContentTrustDto::Trusted),
        ),
        (
            Some(WorkspaceContentTrustDto::Trusted),
            None,
            Some(WorkspaceContentTrustDto::Trusted),
        ),
        (
            None,
            Some(WorkspaceContentTrustDto::Untrusted),
            Some(WorkspaceContentTrustDto::Untrusted),
        ),
    ] {
        let mut raw = PersistentPolicyConfig::default();
        raw.workspace_trust.insert(
            r"C:\Repo\App".to_owned(),
            WorkspaceTrustEntryDto {
                content_trust: first,
                ..Default::default()
            },
        );
        raw.workspace_trust.insert(
            r"c:\repo\app\".to_owned(),
            WorkspaceTrustEntryDto {
                content_trust: second,
                ..Default::default()
            },
        );
        let merged = validate_persistent_policy_config(&raw).unwrap();
        assert_eq!(merged.workspace_trust.len(), 1);
        assert_eq!(
            merged
                .find_workspace_trust(r"C:\Repo\App")
                .unwrap()
                .content_trust,
            expected
        );
    }

    // 2. prune_forbidden_extra_dirs 必须复用 entry.is_empty()，保留仅含 contentTrust 的条目。
    let mut cfg = PersistentPolicyConfig::default();
    cfg.protected_paths.push("**/secrets_zone/**".to_owned());
    cfg.workspace_trust.insert(
        "/repo/only-trust".to_owned(),
        WorkspaceTrustEntryDto {
            extra_dirs: vec![WorkspaceExtraDirDto {
                canonical_dir: "/tmp/secrets_zone/sub".to_owned(),
                access: PathAccessKind::Read,
            }],
            content_trust: Some(WorkspaceContentTrustDto::Trusted),
            ..Default::default()
        },
    );
    cfg.workspace_trust.insert(
        "/repo/no-trust".to_owned(),
        WorkspaceTrustEntryDto {
            extra_dirs: vec![WorkspaceExtraDirDto {
                canonical_dir: "/tmp/secrets_zone/sub".to_owned(),
                access: PathAccessKind::Read,
            }],
            content_trust: None,
            ..Default::default()
        },
    );
    cfg.prune_forbidden_extra_dirs();
    assert!(!cfg.workspace_trust.contains_key("/repo/no-trust"));
    let kept = cfg
        .workspace_trust
        .get("/repo/only-trust")
        .expect("仅含 contentTrust 的工作区条目不得被 prune_forbidden_extra_dirs 静默删除");
    assert!(kept.extra_dirs.is_empty());
    assert_eq!(kept.content_trust, Some(WorkspaceContentTrustDto::Trusted));

    // 3. set_workspace_content_trust 等价归并、幂等与 fail-closed 查询。
    assert!(!cfg.is_workspace_content_trusted("/repo/unknown"));
    assert!(cfg.is_workspace_content_trusted("/repo/only-trust"));
    assert!(
        !cfg.set_workspace_content_trust("/repo/only-trust/", WorkspaceContentTrustDto::Trusted)
            .unwrap(),
        "重复写入相同决策应幂等返回 false"
    );
    assert!(
        cfg.set_workspace_content_trust("/repo/only-trust/", WorkspaceContentTrustDto::Untrusted)
            .unwrap()
    );
    assert!(!cfg.is_workspace_content_trusted("/repo/only-trust"));
    assert_eq!(cfg.workspace_trust.len(), 1);

    // 4. 定向撤销 content_trust：仅含 content_trust 时移除工作区键；伴随其他授权时仅置 None。
    assert!(
        cfg.revoke_workspace_trust("/repo/only-trust", &RevokeTrustTargetDto::ContentTrust)
            .unwrap()
    );
    assert!(cfg.workspace_trust.is_empty());

    let tmp_mixed = std::env::temp_dir().join(format!("zach-pol-mixed-{}", std::process::id()));
    let mixed_ext = tmp_mixed.join("shared");
    fs::create_dir_all(&mixed_ext).unwrap();
    let mixed_ext_str = strip_display_path(&mixed_ext)
        .to_string_lossy()
        .into_owned();
    let expected_prefixes = vec![CommandPrefixRuleDto {
        shell: ShellKind::Pwsh,
        prefix: vec!["cargo".to_owned(), "test".to_owned()],
    }];
    let expected_extra_dirs = vec![WorkspaceExtraDirDto {
        canonical_dir: mixed_ext_str,
        access: PathAccessKind::Read,
    }];
    let expected_tools = vec!["custom_fetch".to_owned()];

    cfg.workspace_trust.insert(
        r"C:\Repo\Mixed".to_owned(),
        WorkspaceTrustEntryDto {
            command_prefixes: expected_prefixes.clone(),
            extra_dirs: expected_extra_dirs.clone(),
            allowed_tools: expected_tools.clone(),
            content_trust: Some(WorkspaceContentTrustDto::Trusted),
        },
    );
    assert!(
        cfg.revoke_workspace_trust(r"c:\repo\mixed\", &RevokeTrustTargetDto::ContentTrust)
            .unwrap()
    );
    let mixed = cfg
        .find_workspace_trust(r"C:\Repo\Mixed")
        .expect("存在其余审批项时撤销 content_trust 应保留工作区键");
    assert_eq!(mixed.content_trust, None);
    assert_eq!(mixed.command_prefixes, expected_prefixes);
    assert_eq!(mixed.extra_dirs, expected_extra_dirs);
    assert_eq!(mixed.allowed_tools, expected_tools);
    assert!(
        !cfg.is_workspace_content_trusted(r"C:\Repo\Mixed"),
        "工作区已有审批项但 contentTrust 为 None 时必须 fail-closed 返回 false"
    );
    assert!(
        !cfg.revoke_workspace_trust(r"C:\Repo\Mixed", &RevokeTrustTargetDto::ContentTrust)
            .unwrap(),
        "重复撤销已为空的 content_trust 应返回 false"
    );

    // set_workspace_content_trust 切换 Trusted 与 Untrusted 时绝不得清空既有三类审批授权。
    assert!(
        cfg.set_workspace_content_trust(r"c:\repo\mixed", WorkspaceContentTrustDto::Trusted)
            .unwrap()
    );
    assert!(cfg.is_workspace_content_trusted(r"C:\Repo\Mixed"));
    let after_trusted = cfg.find_workspace_trust(r"C:\Repo\Mixed").unwrap();
    assert_eq!(
        after_trusted.content_trust,
        Some(WorkspaceContentTrustDto::Trusted)
    );
    assert_eq!(after_trusted.command_prefixes, expected_prefixes);
    assert_eq!(after_trusted.extra_dirs, expected_extra_dirs);
    assert_eq!(after_trusted.allowed_tools, expected_tools);

    assert!(
        cfg.set_workspace_content_trust(r"C:\Repo\Mixed\", WorkspaceContentTrustDto::Untrusted)
            .unwrap()
    );
    assert!(!cfg.is_workspace_content_trusted(r"C:\Repo\Mixed"));
    let after_untrusted = cfg.find_workspace_trust(r"C:\Repo\Mixed").unwrap();
    assert_eq!(
        after_untrusted.content_trust,
        Some(WorkspaceContentTrustDto::Untrusted)
    );
    assert_eq!(after_untrusted.command_prefixes, expected_prefixes);
    assert_eq!(after_untrusted.extra_dirs, expected_extra_dirs);
    assert_eq!(after_untrusted.allowed_tools, expected_tools);

    // 5. All 清空全部 4 项（含 content_trust）。
    assert!(
        cfg.revoke_workspace_trust(r"C:\Repo\Mixed", &RevokeTrustTargetDto::All)
            .unwrap()
    );
    assert!(cfg.workspace_trust.is_empty());
    let _ = fs::remove_dir_all(&tmp_mixed);
}
