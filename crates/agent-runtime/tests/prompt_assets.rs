//! T-159：`agent-runtime` 提示词资产管理快照、原子 CRUD、技能目录导入、提示词设置更新与受控目录解析集成测试（A1～A3）。

use std::fs;
use std::path::Path;
#[cfg(windows)]
use std::process::Command;
use std::sync::Arc;

use agent_core::{ApprovalMode, ReasoningEffort};
use agent_runtime::{
    ChatRuntime, GetPromptAssetsSnapshotInput, ImportSkillDirectoryInput, IpcErrorCode,
    PromptAssetDeleteInput, PromptAssetDirKind, PromptAssetSaveInput, PromptAssetScopeDto,
    PromptDiagnosticSeverityDto, SetWorkspaceContentTrustInput, TemplateArgSpecDto,
    UpdatePromptSettingsInput, WorkspaceContentTrustDto, validate_and_canonicalize_workspace_root,
};

use super::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::created("prompt-assets", tag, Some("cfg"))
}

fn make_runtime(tmp: &TempDir) -> Arc<ChatRuntime> {
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t159-test",
        driver as Arc<dyn super::common::MockCredDriver>,
    ));
    Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .expect("构造 ChatRuntime 失败")
            .with_policy_path(tmp.policy_path()),
    )
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("创建父目录应成功");
    }
    fs::write(path, content).expect("写入文件应成功");
}

fn create_dir_link(link_path: &Path, target: &Path) {
    if let Some(parent) = link_path.parent() {
        fs::create_dir_all(parent).expect("创建链接父目录应成功");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link_path).expect("Unix 创建目录符号链接应成功");
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_dir(target, link_path) {
            Ok(()) => {}
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied
                    || err.raw_os_error() == Some(1314) =>
            {
                let link_win = link_path.to_string_lossy().replace('/', "\\");
                let target_win = target.to_string_lossy().replace('/', "\\");
                let status = Command::new("cmd")
                    .args(["/C", "mklink", "/J", &link_win, &target_win])
                    .status()
                    .expect("调用 cmd mklink /J 应成功");
                assert!(
                    status.success(),
                    "mklink /J 创建目录联接失败: {} -> {}",
                    link_path.display(),
                    target.display()
                );
            }
            Err(err) => panic!(
                "创建 Windows 目录符号链接失败 ({} -> {}): {err}",
                link_path.display(),
                target.display()
            ),
        }
    }
}

#[tokio::test]
async fn snapshot_respects_workspace_trust_external_toggle_budget_diagnostics_and_missing_tools() {
    let tmp = temp_dir("snapshot");
    let cfg = tmp.config_dir();
    let ws = tmp.workspace("ws");
    let ws_raw = ws.to_string_lossy().into_owned();
    let canonical_ws = validate_and_canonicalize_workspace_root(&ws_raw).unwrap();

    // 全局画像（>8KiB 触发 profile_truncated）、全局启用/禁用预设、全局规则（>8KiB 触发 rule_truncated）、技能与模板
    write_file(
        &cfg.join(prompt_kit::PROFILE_FILENAME),
        &format!("---\nenabled: true\n---\n{}", "P".repeat(10_000)),
    );
    write_file(
        &cfg.join("presets/disabled-preset.md"),
        "---\nid: disabled-preset\nname: 已停用\ndescription: 禁用态预设也需出现在资产快照中\nenabled: false\n---\nDISABLED",
    );
    write_file(
        &cfg.join("rules/global-long.md"),
        &format!(
            "---\ntitle: 超长全局规则\nenabled: true\n---\n{}",
            "G".repeat(10_000)
        ),
    );
    write_file(
        &cfg.join("skills/probe-skill/SKILL.md"),
        "---\nname: probe-skill\ndescription: 检查缺失工具计算\nmetadata:\n  zach:\n    display-name: 工具探测技能\n    required-tools:\n      - read\n      - missing_custom_tool\n---\n使用步骤",
    );
    write_file(
        &cfg.join("templates/global-tpl.md"),
        "---\ntitle: 全局模板\ndescription: 描述\n---\n内容={{input}}",
    );

    // 工作区内部资产 + 外部 AGENTS.md
    write_file(
        &ws.join("AGENTS.md"),
        "# WS AGENTS RULE\nWORKSPACE_EXTERNAL",
    );
    write_file(
        &ws.join(".agents/rules/ws-rule.md"),
        "---\ntitle: 工作区内部规则\n---\nWS_INTERNAL",
    );
    write_file(
        &ws.join(".agents/skills/ws-skill/SKILL.md"),
        "---\nname: ws-skill\ndescription: 工作区技能\n---\nWS_SKILL",
    );
    write_file(
        &ws.join(".agents/templates/ws-tpl.md"),
        "---\ntitle: 工作区模板\n---\nWS_TPL",
    );

    let runtime = make_runtime(&tmp);

    // 1. 无工作区快照：read 与 missing_custom_tool 均缺失
    let no_ws = runtime
        .get_prompt_assets_snapshot(GetPromptAssetsSnapshotInput {
            workspace_root: None,
        })
        .await
        .unwrap();
    assert!(!no_ws.workspace_trusted);
    assert_eq!(no_ws.workspace_root, None);
    let profile_no_ws = no_ws.profile.as_ref().expect("应发现全局小写 profile.md");
    assert!(profile_no_ws.enabled);
    assert_eq!(profile_no_ws.source_path, prompt_kit::PROFILE_FILENAME);
    let global_skill_no_ws = no_ws
        .skills
        .iter()
        .find(|s| s.id == "probe-skill")
        .expect("应发现全局 probe-skill");
    assert_eq!(
        global_skill_no_ws.missing_tools,
        vec!["read".to_owned(), "missing_custom_tool".to_owned()]
    );
    // disabled preset 必须在 snapshot.presets 中可见且 enabled=false
    let disabled_preset = no_ws
        .presets
        .iter()
        .find(|p| p.id == "disabled-preset")
        .expect("assets snapshot 必须包含未启用的自定义预设");
    assert!(!disabled_preset.enabled);
    assert!(no_ws.diagnostics.iter().any(
        |d| d.code == "profile_truncated" && d.severity == PromptDiagnosticSeverityDto::Warning
    ));
    assert!(
        no_ws
            .diagnostics
            .iter()
            .any(|d| d.code == "rule_truncated"
                && d.severity == PromptDiagnosticSeverityDto::Warning)
    );

    // 2. 未信任工作区传入：工作区规则/技能/模板严格零泄漏，但工作区绑定工具可用（read 不再缺失）
    let untrusted = runtime
        .get_prompt_assets_snapshot(GetPromptAssetsSnapshotInput {
            workspace_root: Some(ws_raw.clone()),
        })
        .await
        .unwrap();
    assert!(!untrusted.workspace_trusted);
    assert_eq!(
        untrusted.workspace_root.as_deref(),
        Some(canonical_ws.as_str())
    );
    assert!(
        !untrusted
            .rules
            .iter()
            .any(|r| r.scope == PromptAssetScopeDto::Workspace)
    );
    assert!(
        !untrusted
            .skills
            .iter()
            .any(|s| s.scope == PromptAssetScopeDto::Workspace)
    );
    assert!(
        !untrusted
            .templates
            .iter()
            .any(|t| t.scope == PromptAssetScopeDto::Workspace)
    );
    let probe_with_ws = untrusted
        .skills
        .iter()
        .find(|s| s.id == "probe-skill")
        .unwrap();
    assert_eq!(
        probe_with_ws.missing_tools,
        vec!["missing_custom_tool".to_owned()]
    );

    // 3. 设为 Trusted 后：工作区 .agents/* 与 AGENTS.md 均以 readonly=true 出现在快照中
    runtime
        .set_workspace_content_trust(SetWorkspaceContentTrustInput {
            workspace_root: ws_raw.clone(),
            decision: WorkspaceContentTrustDto::Trusted,
        })
        .await
        .unwrap();
    let trusted = runtime
        .get_prompt_assets_snapshot(GetPromptAssetsSnapshotInput {
            workspace_root: Some(ws_raw.clone()),
        })
        .await
        .unwrap();
    assert!(trusted.workspace_trusted);
    assert!(trusted.settings.external_instructions_enabled);
    let ws_rules: Vec<_> = trusted
        .rules
        .iter()
        .filter(|r| r.scope == PromptAssetScopeDto::Workspace)
        .collect();
    assert!(ws_rules.iter().all(|r| r.readonly));
    assert!(ws_rules.iter().any(|r| r.source_path == "AGENTS.md"));
    assert!(ws_rules.iter().any(|r| r.id == "ws-rule"));
    assert!(
        trusted
            .skills
            .iter()
            .any(|s| s.id == "ws-skill" && s.scope == PromptAssetScopeDto::Workspace && s.readonly)
    );
    assert!(
        trusted
            .templates
            .iter()
            .any(|t| t.id == "ws-tpl" && t.scope == PromptAssetScopeDto::Workspace && t.readonly)
    );

    // 4. 关闭 external_instructions_enabled：仅 AGENTS.md 等外部指令不再发现，.agents/rules 保留
    let updated_settings = runtime
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: None,
            external_instructions_enabled: false,
            extended_prompt_cache_ttl: false,
        })
        .await
        .unwrap();
    assert!(!updated_settings.external_instructions_enabled);
    let after_toggle = runtime
        .get_prompt_assets_snapshot(GetPromptAssetsSnapshotInput {
            workspace_root: Some(ws_raw),
        })
        .await
        .unwrap();
    assert!(!after_toggle.settings.external_instructions_enabled);
    assert!(
        !after_toggle
            .rules
            .iter()
            .any(|r| r.scope == PromptAssetScopeDto::Workspace && r.source_path == "AGENTS.md")
    );
    assert!(
        after_toggle
            .rules
            .iter()
            .any(|r| r.scope == PromptAssetScopeDto::Workspace && r.id == "ws-rule")
    );
}

#[tokio::test]
async fn save_and_delete_prompt_assets_roundtrip_and_readonly_or_reserved_guards() {
    let tmp = temp_dir("crud");
    let cfg = tmp.config_dir();
    let outside = tmp.subdir("outside_victim");
    write_file(&outside.join("important.txt"), "DO_NOT_DELETE");

    let runtime = make_runtime(&tmp);

    // 1. Profile 保存与清空往返（含正文内 `---`）
    let snap = runtime
        .save_prompt_asset(PromptAssetSaveInput::Profile {
            enabled: true,
            body: "---\n第一段\n---\n第二段".into(),
        })
        .await
        .unwrap();
    let prof = snap.profile.expect("应返回已保存的 Profile");
    assert!(prof.enabled);
    assert_eq!(prof.body, "---\n第一段\n---\n第二段");

    let snap = runtime
        .delete_prompt_asset(PromptAssetDeleteInput::Profile {})
        .await
        .unwrap();
    assert_eq!(snap.profile, None);

    // 2. Preset 保存、list_presets 可见性控制、禁用后从 list_presets 隐藏但快照保留、再删除
    let snap = runtime
        .save_prompt_asset(PromptAssetSaveInput::Preset {
            id: "rust-coach".into(),
            name: "Rust 教练".into(),
            description: "聚焦系统与并发".into(),
            enabled: true,
            body: "严格所有权检查。".into(),
            default_model: Some("claude-sonnet-4-5".into()),
            default_reasoning_effort: Some(ReasoningEffort::High.into()),
            default_approval_mode: Some(ApprovalMode::ReadOnly),
            allowed_tools: Some(vec![]),
            allowed_skills: Some(vec!["rust-review".into()]),
        })
        .await
        .unwrap();
    let saved_preset = snap.presets.iter().find(|p| p.id == "rust-coach").unwrap();
    assert_eq!(saved_preset.scope, PromptAssetScopeDto::Global);
    assert!(!saved_preset.readonly);
    assert!(saved_preset.enabled);
    assert_eq!(saved_preset.allowed_tools, Some(vec![]));
    assert!(
        runtime
            .list_presets()
            .presets
            .iter()
            .any(|p| p.id == "rust-coach")
    );

    let snap = runtime
        .save_prompt_asset(PromptAssetSaveInput::Preset {
            id: "rust-coach".into(),
            name: "Rust 教练".into(),
            description: "暂时停用".into(),
            enabled: false,
            body: "严格所有权检查。".into(),
            default_model: None,
            default_reasoning_effort: None,
            default_approval_mode: None,
            allowed_tools: None,
            allowed_skills: None,
        })
        .await
        .unwrap();
    assert!(
        snap.presets
            .iter()
            .any(|p| p.id == "rust-coach" && !p.enabled)
    );
    assert!(
        !runtime
            .list_presets()
            .presets
            .iter()
            .any(|p| p.id == "rust-coach")
    );
    let snap = runtime
        .delete_prompt_asset(PromptAssetDeleteInput::Preset {
            id: "rust-coach".into(),
            scope: Some(PromptAssetScopeDto::Global),
        })
        .await
        .unwrap();
    assert!(!snap.presets.iter().any(|p| p.id == "rust-coach"));

    // 3. Rule 与 Template 往返与删除
    let snap = runtime
        .save_prompt_asset(PromptAssetSaveInput::Rule {
            id: "ts-strict".into(),
            title: "TS 严格类型".into(),
            description: "禁止 any".into(),
            enabled: true,
            paths: vec!["src/**/*.ts".into()],
            body: "始终使用精确类型。".into(),
        })
        .await
        .unwrap();
    let saved_rule = snap.rules.iter().find(|r| r.id == "ts-strict").unwrap();
    assert_eq!(saved_rule.paths, vec!["src/**/*.ts".to_owned()]);
    let snap = runtime
        .delete_prompt_asset(PromptAssetDeleteInput::Rule {
            id: "ts-strict".into(),
            scope: None,
        })
        .await
        .unwrap();
    assert!(!snap.rules.iter().any(|r| r.id == "ts-strict"));

    let snap = runtime
        .save_prompt_asset(PromptAssetSaveInput::Template {
            id: "pr-review".into(),
            title: "PR 审查".into(),
            description: "按模块审查".into(),
            args: vec![TemplateArgSpecDto {
                name: "scope".into(),
                label: Some("范围".into()),
                description: None,
                default_value: Some("all".into()),
                required: false,
            }],
            body: "审查范围：{{scope}} {{input}}".into(),
        })
        .await
        .unwrap();
    assert!(
        snap.templates
            .iter()
            .any(|t| t.id == "pr-review" && t.args.len() == 1)
    );
    let snap = runtime
        .delete_prompt_asset(PromptAssetDeleteInput::Template {
            id: "pr-review".into(),
            scope: Some(PromptAssetScopeDto::Global),
        })
        .await
        .unwrap();
    assert!(!snap.templates.iter().any(|t| t.id == "pr-review"));

    // 4. 红线边界：code-assistant 只读、保留模板 slug、非法 ID/控制字符、非 Global 删除与软链技能目录删除
    let err = runtime
        .save_prompt_asset(PromptAssetSaveInput::Preset {
            id: "code-assistant".into(),
            name: "劫持".into(),
            description: String::new(),
            enabled: true,
            body: "hijack".into(),
            default_model: None,
            default_reasoning_effort: None,
            default_approval_mode: None,
            allowed_tools: None,
            allowed_skills: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    for reserved in ["compact", "skill"] {
        let err = runtime
            .save_prompt_asset(PromptAssetSaveInput::Template {
                id: reserved.into(),
                title: "Reserved".into(),
                description: String::new(),
                args: vec![],
                body: "nope".into(),
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    for bad_id in ["../escape", "bad\nid", "a\0b", ""] {
        let err = runtime
            .save_prompt_asset(PromptAssetSaveInput::Rule {
                id: bad_id.into(),
                title: "Bad".into(),
                description: String::new(),
                enabled: true,
                paths: vec![],
                body: "bad".into(),
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    let err = runtime
        .delete_prompt_asset(PromptAssetDeleteInput::Preset {
            id: "code-assistant".into(),
            scope: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    for ro_scope in [
        PromptAssetScopeDto::Workspace,
        PromptAssetScopeDto::Builtin,
        PromptAssetScopeDto::CapabilityPack,
    ] {
        let err = runtime
            .delete_prompt_asset(PromptAssetDeleteInput::Rule {
                id: "any-rule".into(),
                scope: Some(ro_scope),
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    create_dir_link(&cfg.join("skills/evil-link-skill"), &outside);
    let err = runtime
        .delete_prompt_asset(PromptAssetDeleteInput::Skill {
            id: "evil-link-skill".into(),
            scope: Some(PromptAssetScopeDto::Global),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert_eq!(
        fs::read_to_string(outside.join("important.txt")).unwrap(),
        "DO_NOT_DELETE"
    );

    // 超过 256 KiB 写入前即被拒绝，且不得生成损坏资产文件
    let oversized_err = runtime
        .save_prompt_asset(PromptAssetSaveInput::Rule {
            id: "too-large-rule".into(),
            title: "过大规则".into(),
            description: String::new(),
            enabled: true,
            paths: vec![],
            body: "B".repeat(prompt_kit::MAX_ASSET_FILE_READ_BYTES + 128),
        })
        .await
        .unwrap_err();
    assert_eq!(oversized_err.code, IpcErrorCode::InvalidInput);
    assert!(!cfg.join("rules/too-large-rule.md").exists());
}

#[tokio::test]
async fn import_skill_directory_handles_conflict_overwrite_security_and_limits() {
    let tmp = temp_dir("skill-import");
    let ws = tmp.workspace("ws");
    let ws_raw = ws.to_string_lossy().into_owned();
    let skill_src = tmp.subdir("import-src/my-skill");
    write_file(
        &skill_src.join("SKILL.md"),
        "---\nname: my-skill\ndescription: v1\n---\n执行 V1",
    );
    write_file(
        &skill_src.join("zach.yaml"),
        "display-name: 我的技能\nrequired-tools:\n  - read\n  - unavail_tool\n",
    );
    write_file(&skill_src.join("scripts/helper.py"), "print('v1')");

    let runtime = make_runtime(&tmp);

    // 1. 首次导入成功并计算 fileCount/totalBytes/missingTools
    let imported = runtime
        .import_skill_directory(ImportSkillDirectoryInput {
            source_dir: skill_src.to_string_lossy().into_owned(),
            overwrite: false,
        })
        .await
        .unwrap();
    assert!(!imported.replaced_existing);
    assert_eq!(imported.file_count, 3);
    assert!(imported.total_bytes > 0);
    assert_eq!(imported.skill.id, "my-skill");
    assert_eq!(imported.skill.scope, PromptAssetScopeDto::Global);
    assert!(!imported.skill.readonly);
    assert_eq!(
        imported.skill.missing_tools,
        vec!["read".to_owned(), "unavail_tool".to_owned()]
    );

    // 工作区存在时快照中 read 不再缺失
    let snap = runtime
        .get_prompt_assets_snapshot(GetPromptAssetsSnapshotInput {
            workspace_root: Some(ws_raw),
        })
        .await
        .unwrap();
    let in_snap = snap.skills.iter().find(|s| s.id == "my-skill").unwrap();
    assert_eq!(in_snap.missing_tools, vec!["unavail_tool".to_owned()]);

    // 2. overwrite=false 冲突返回结构化 Conflict，overwrite=true 覆盖成功
    let conflict_err = runtime
        .import_skill_directory(ImportSkillDirectoryInput {
            source_dir: skill_src.to_string_lossy().into_owned(),
            overwrite: false,
        })
        .await
        .unwrap_err();
    assert_eq!(conflict_err.code, IpcErrorCode::Conflict);
    assert!(!conflict_err.retryable);

    write_file(
        &skill_src.join("SKILL.md"),
        "---\nname: my-skill\ndisplay-name: 我的技能V2\ndescription: v2\n---\n执行 V2",
    );
    let overwritten = runtime
        .import_skill_directory(ImportSkillDirectoryInput {
            source_dir: skill_src.to_string_lossy().into_owned(),
            overwrite: true,
        })
        .await
        .unwrap();
    assert!(overwritten.replaced_existing);
    assert_eq!(overwritten.skill.description, "v2");

    // 可正常删除已导入全局技能
    let after_del = runtime
        .delete_prompt_asset(PromptAssetDeleteInput::Skill {
            id: "my-skill".into(),
            scope: Some(PromptAssetScopeDto::Global),
        })
        .await
        .unwrap();
    assert!(!after_del.skills.iter().any(|s| s.id == "my-skill"));

    // 3. 安全拒绝：相对路径、UNC、缺少 SKILL.md、源含软链/联接、>100 文件、>10 MiB
    for bad_dir in ["relative/my-skill", r"\\server\share\skill", ""] {
        let err = runtime
            .import_skill_directory(ImportSkillDirectoryInput {
                source_dir: bad_dir.into(),
                overwrite: false,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    let missing_md = tmp.subdir("no-md-skill");
    write_file(&missing_md.join("README.md"), "not a skill");
    let err = runtime
        .import_skill_directory(ImportSkillDirectoryInput {
            source_dir: missing_md.to_string_lossy().into_owned(),
            overwrite: false,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    let outside = tmp.subdir("outside_skill_secret");
    write_file(&outside.join("secret.txt"), "SECRET");
    let link_skill = tmp.subdir("link-skill");
    write_file(
        &link_skill.join("SKILL.md"),
        "---\nname: link-skill\n---\nbody",
    );
    create_dir_link(&link_skill.join("linked_dir"), &outside);
    let err = runtime
        .import_skill_directory(ImportSkillDirectoryInput {
            source_dir: link_skill.to_string_lossy().into_owned(),
            overwrite: false,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    let many_files_skill = tmp.subdir("many-files-skill");
    write_file(
        &many_files_skill.join("SKILL.md"),
        "---\nname: many-files-skill\n---\nbody",
    );
    for idx in 0..101 {
        write_file(&many_files_skill.join(format!("extra/{idx}.txt")), "x");
    }
    let err = runtime
        .import_skill_directory(ImportSkillDirectoryInput {
            source_dir: many_files_skill.to_string_lossy().into_owned(),
            overwrite: false,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    let huge_skill = tmp.subdir("huge-skill");
    write_file(
        &huge_skill.join("SKILL.md"),
        "---\nname: huge-skill\n---\nbody",
    );
    fs::write(
        huge_skill.join("payload.bin"),
        vec![b'a'; 10 * 1024 * 1024 + 64],
    )
    .unwrap();
    let err = runtime
        .import_skill_directory(ImportSkillDirectoryInput {
            source_dir: huge_skill.to_string_lossy().into_owned(),
            overwrite: false,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
}

#[tokio::test]
async fn update_prompt_settings_validates_preset_reference_and_persists_across_restart() {
    let tmp = temp_dir("settings");
    let runtime = make_runtime(&tmp);

    // 不存在的预设与未启用预设均必须被拒绝
    let missing_err = runtime
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: Some("nonexistent-preset".into()),
            external_instructions_enabled: true,
            extended_prompt_cache_ttl: false,
        })
        .await
        .unwrap_err();
    assert_eq!(missing_err.code, IpcErrorCode::InvalidInput);

    runtime
        .save_prompt_asset(PromptAssetSaveInput::Preset {
            id: "disabled-one".into(),
            name: "禁用预设".into(),
            description: String::new(),
            enabled: false,
            body: "disabled".into(),
            default_model: None,
            default_reasoning_effort: None,
            default_approval_mode: None,
            allowed_tools: None,
            allowed_skills: None,
        })
        .await
        .unwrap();
    let disabled_err = runtime
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: Some("disabled-one".into()),
            external_instructions_enabled: true,
            extended_prompt_cache_ttl: false,
        })
        .await
        .unwrap_err();
    assert_eq!(disabled_err.code, IpcErrorCode::InvalidInput);

    // 启用预设设置后落盘并跨重启保留
    runtime
        .save_prompt_asset(PromptAssetSaveInput::Preset {
            id: "enabled-one".into(),
            name: "启用预设".into(),
            description: String::new(),
            enabled: true,
            body: "active".into(),
            default_model: None,
            default_reasoning_effort: None,
            default_approval_mode: None,
            allowed_tools: None,
            allowed_skills: None,
        })
        .await
        .unwrap();
    let saved = runtime
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: Some("enabled-one".into()),
            external_instructions_enabled: false,
            extended_prompt_cache_ttl: true,
        })
        .await
        .unwrap();
    assert_eq!(saved.default_preset_id.as_deref(), Some("enabled-one"));
    assert!(!saved.external_instructions_enabled);
    assert!(saved.extended_prompt_cache_ttl);

    let reloaded = make_runtime(&tmp);
    let snap = reloaded
        .get_prompt_assets_snapshot(GetPromptAssetsSnapshotInput {
            workspace_root: None,
        })
        .await
        .unwrap();
    assert_eq!(
        snap.settings.default_preset_id.as_deref(),
        Some("enabled-one")
    );
    assert!(!snap.settings.external_instructions_enabled);
    assert!(snap.settings.extended_prompt_cache_ttl);
    assert_eq!(
        reloaded.list_presets().default_preset_id.as_deref(),
        Some("enabled-one")
    );

    // 清空 defaultPresetId
    let cleared = reloaded
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: None,
            external_instructions_enabled: true,
            extended_prompt_cache_ttl: false,
        })
        .await
        .unwrap();
    assert_eq!(cleared.default_preset_id, None);
    assert!(cleared.external_instructions_enabled);
    assert!(!cleared.extended_prompt_cache_ttl);

    // 将 enabled-one 设为默认预设后，禁用或删除该预设都必须同步清空 settings.defaultPresetId
    reloaded
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: Some("enabled-one".into()),
            external_instructions_enabled: true,
            extended_prompt_cache_ttl: false,
        })
        .await
        .unwrap();
    let after_disable = reloaded
        .save_prompt_asset(PromptAssetSaveInput::Preset {
            id: "enabled-one".into(),
            name: "启用预设".into(),
            description: String::new(),
            enabled: false,
            body: "active".into(),
            default_model: None,
            default_reasoning_effort: None,
            default_approval_mode: None,
            allowed_tools: None,
            allowed_skills: None,
        })
        .await
        .unwrap();
    assert_eq!(after_disable.settings.default_preset_id, None);
    assert_eq!(reloaded.list_presets().default_preset_id, None);
    let follow_up = reloaded
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: after_disable.settings.default_preset_id.clone(),
            external_instructions_enabled: false,
            extended_prompt_cache_ttl: false,
        })
        .await
        .unwrap();
    assert!(!follow_up.external_instructions_enabled);

    // 重新启用并设为默认预设后删除之，同样需同步清空并跨重启生效
    reloaded
        .save_prompt_asset(PromptAssetSaveInput::Preset {
            id: "enabled-one".into(),
            name: "启用预设".into(),
            description: String::new(),
            enabled: true,
            body: "active".into(),
            default_model: None,
            default_reasoning_effort: None,
            default_approval_mode: None,
            allowed_tools: None,
            allowed_skills: None,
        })
        .await
        .unwrap();
    reloaded
        .update_prompt_settings(UpdatePromptSettingsInput {
            default_preset_id: Some("enabled-one".into()),
            external_instructions_enabled: true,
            extended_prompt_cache_ttl: false,
        })
        .await
        .unwrap();
    let after_delete = reloaded
        .delete_prompt_asset(PromptAssetDeleteInput::Preset {
            id: "enabled-one".into(),
            scope: Some(PromptAssetScopeDto::Global),
        })
        .await
        .unwrap();
    assert_eq!(after_delete.settings.default_preset_id, None);
    assert_eq!(reloaded.list_presets().default_preset_id, None);
    let restarted = make_runtime(&tmp);
    let restarted_snap = restarted
        .get_prompt_assets_snapshot(GetPromptAssetsSnapshotInput {
            workspace_root: None,
        })
        .await
        .unwrap();
    assert_eq!(restarted_snap.settings.default_preset_id, None);
}

#[tokio::test]
async fn resolve_prompt_assets_dir_creates_all_five_kinds_and_blocks_symlink() {
    let tmp = temp_dir("dirs");
    let runtime = make_runtime(&tmp);
    let root_dir = runtime
        .resolve_prompt_assets_dir(PromptAssetDirKind::Root)
        .await
        .unwrap();
    assert!(root_dir.is_dir());
    let canonical_cfg = fs::canonicalize(tmp.config_dir()).unwrap();
    assert_eq!(fs::canonicalize(&root_dir).unwrap(), canonical_cfg);

    for (kind, sub) in [
        (PromptAssetDirKind::Presets, "presets"),
        (PromptAssetDirKind::Rules, "rules"),
        (PromptAssetDirKind::Skills, "skills"),
        (PromptAssetDirKind::Templates, "templates"),
    ] {
        let resolved = runtime.resolve_prompt_assets_dir(kind).await.unwrap();
        assert!(resolved.is_dir());
        assert_eq!(
            fs::canonicalize(&resolved).unwrap(),
            canonical_cfg.join(sub)
        );
    }

    // 符号链接 / 目录联接拦截
    let tmp_link = temp_dir("dirs-link");
    let outside = tmp_link.subdir("outside_dir");
    create_dir_link(&tmp_link.config_dir().join("skills"), &outside);
    let link_runtime = make_runtime(&tmp_link);
    let err = link_runtime
        .resolve_prompt_assets_dir(PromptAssetDirKind::Skills)
        .await
        .unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
}
