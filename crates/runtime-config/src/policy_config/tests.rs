use std::fs;
use std::path::Path;

use agent_core::{ApprovalMode, PathAccessKind, RememberPayload, ShellKind};
use workspace_sandbox::strip_display_path;

use runtime_dto::{
    CommandPrefixRuleDto, RevokeTrustTargetDto, RevokeWorkspaceTrustInput, SaveSecurityPolicyInput,
    WorkspaceExtraDirDto, WorkspaceTrustEntryDto,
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
        },
    );

    let validated = validate_persistent_policy_config(&raw).expect("应当成功合并");
    assert_eq!(validated.workspace_trust.len(), 1);
    let entry = validated.workspace_trust.values().next().unwrap();
    assert_eq!(entry.command_prefixes.len(), 1);
    assert_eq!(entry.extra_dirs.len(), 1);
    assert_eq!(entry.extra_dirs[0].access, PathAccessKind::Write);
    assert_eq!(entry.allowed_tools, vec!["custom_fetch"]);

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
