use std::fs;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use agent_core::{
    BeforeToolCall, CancelSource, CoreError, Hook, Tool, ToolCallContext, ToolCapability,
    ToolHookDecision, ToolOutput, ToolProgress, ToolResultContent,
};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{create_dangling_link, create_dir_link, try_create_file_link, write_file};
use crate::{
    AssetSource, CompilePromptInput, MAX_ASSET_FILE_READ_BYTES, PromptCompiler,
    PromptDiagnosticKind, SkillCompileOptions, SkillContextMode, SkillInvocationMode,
    SkillRuntimeBundle, TOOL_LOAD_SKILL, TOOL_READ_SKILL_RESOURCE, discover_skills,
    discover_workspace_skills, validate_skill_id,
};

fn block_on_ready<F: Future>(fut: F) -> F::Output {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut pinned = Box::pin(fut);
    match Pin::as_mut(&mut pinned).poll(&mut cx) {
        Poll::Ready(val) => val,
        Poll::Pending => panic!("prompt-kit 纯同步工具/Hook Future 不应返回 Pending"),
    }
}

fn call_tool(tool: &dyn Tool, name: &str, arguments: Value) -> ToolOutput {
    let cancel = CancelSource::new();
    block_on_ready(tool.execute(
        ToolCallContext {
            session_id: "sess_test".to_owned(),
            step_index: 0,
            tool_use_id: "tu_1".to_owned(),
            tool_name: name.to_owned(),
            arguments,
        },
        cancel.token(),
        ToolProgress::noop(),
    ))
    .expect("工具不应返回传输级 CoreError")
}

fn call_before_tool(hook: &dyn Hook, tool_name: &str) -> ToolHookDecision {
    let args = json!({});
    let call = BeforeToolCall {
        session_id: "sess_test",
        step_index: 0,
        tool_use_id: "tu_hook",
        tool_name,
        capability: ToolCapability::ReadOnly,
        paths: Vec::new(),
        command: None,
        arguments: &args,
    };
    block_on_ready(hook.before_tool(&call)).expect("Hook 不应返回 CoreError")
}

fn first_text(output: &ToolOutput) -> &str {
    output
        .content
        .iter()
        .find_map(|item| match item {
            ToolResultContent::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .unwrap_or("")
}

#[test]
fn skill_discovery_priority_metadata_merge_and_untrusted_isolation() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");
    let ws = tmp.path().join("ws");

    // 1. 隐藏暂存目录（如 T-158 .tmp-*）与普通说明文件必须被忽略，不产出报错诊断
    write_file(
        &cfg.join("skills/.tmp-import/SKILL.md"),
        "---\nname: tmp\n---\nTEMP",
    );
    write_file(&cfg.join("skills/README.txt"), "not a skill");

    // 2. 全局技能：含 metadata 兼容与旁路 zach.yaml 覆盖测试
    write_file(
        &cfg.join("skills/shared-skill/SKILL.md"),
        "---\nname: shared-skill\ndescription: Global desc\ncompatibility: Requires curl\nmetadata:\n  displayName: 全局展示名\n  icon: globe\n  domains: \"writing, research\"\n  invocation: manual_only\n  requiredTools: [read]\n---\nGLOBAL_SKILL_BODY",
    );
    write_file(
        &cfg.join("skills/global-only/SKILL.md"),
        "---\nname: global-only\ndescription: Only global\nmetadata:\n  displayName: 仅全局\n  icon: book\n  domains: [docs]\n  invocation: manual_only\n  requiredTools: \"read, grep\"\n  restrictedTools: [read, grep]\n  contextMode: fork\n---\nGLOBAL_ONLY_BODY",
    );
    write_file(
        &cfg.join("skills/global-only/zach.yaml"),
        "displayName: 覆盖展示名\ninvocation: auto\nrestrictedTools:\n  - read\n",
    );

    // 3. 工作区技能仅扫描通用 .agents/skills（不扫描 .zach/skills 与 .claude/skills）
    write_file(
        &ws.join(".claude/skills/shared-skill/SKILL.md"),
        "---\nname: shared-skill\ndescription: Claude tier\n---\nCLAUDE_BODY",
    );
    write_file(
        &ws.join(".agents/skills/shared-skill/SKILL.md"),
        "---\nname: shared-skill\ndescription: Agents tier wins\n---\nAGENTS_BODY",
    );
    write_file(
        &ws.join(".zach/skills/shared-skill/SKILL.md"),
        "---\nname: shared-skill\ndescription: Zach tier ignored\n---\nZACH_BODY",
    );
    write_file(
        &ws.join(".zach/skills/zach-only/SKILL.md"),
        "---\nname: zach-only\ndescription: From zach dir\n---\nZACH_ONLY_BODY",
    );
    write_file(
        &ws.join(".claude/skills/claude-only/SKILL.md"),
        "---\nname: claude-only\ndescription: From claude dir\n---\nCLAUDE_ONLY_BODY",
    );
    write_file(
        &ws.join(".agents/skills/agent-only/SKILL.md"),
        "---\nname: agent-only\ndescription: From agents dir\ndisable-model-invocation: true\n---\nAGENT_ONLY_BODY",
    );
    // 独立验证覆盖顺序：.agents/skills > user_global，且 .zach/skills、.claude/skills 均不覆盖全局
    write_file(
        &cfg.join("skills/agents-vs-global/SKILL.md"),
        "---\nname: agents-vs-global\ndescription: global\n---\nG",
    );
    write_file(
        &ws.join(".agents/skills/agents-vs-global/SKILL.md"),
        "---\nname: agents-vs-global\ndescription: agents wins\n---\nA",
    );
    write_file(
        &cfg.join("skills/claude-vs-global/SKILL.md"),
        "---\nname: claude-vs-global\ndescription: global\n---\nG",
    );
    write_file(
        &ws.join(".claude/skills/claude-vs-global/SKILL.md"),
        "---\nname: claude-vs-global\ndescription: claude ignored\n---\nC",
    );
    // 同工作区内符号链接指向已有技能目录时应安全去重而不报错
    create_dir_link(
        &ws.join(".agents/skills/zz-shared-alias"),
        &ws.join(".agents/skills/shared-skill"),
    );

    // 未信任工作区（workspace_trusted == false）：工作区技能完全不可见
    assert!(
        discover_workspace_skills(Some(&ws), false)
            .skills
            .is_empty()
    );
    let untrusted = discover_skills(Some(&cfg), Some(&ws), false);
    assert!(
        untrusted.diagnostics.is_empty(),
        "{:?}",
        untrusted.diagnostics
    );
    assert_eq!(
        untrusted
            .skills
            .iter()
            .map(|s| (s.id.as_str(), s.source.clone()))
            .collect::<Vec<_>>(),
        vec![
            ("agents-vs-global", AssetSource::UserGlobal),
            ("claude-vs-global", AssetSource::UserGlobal),
            ("global-only", AssetSource::UserGlobal),
            ("shared-skill", AssetSource::UserGlobal),
        ]
    );
    let global_only = untrusted
        .skills
        .iter()
        .find(|s| s.id == "global-only")
        .unwrap();
    assert_eq!(global_only.display_name, "覆盖展示名");
    assert_eq!(global_only.icon.as_deref(), Some("book"));
    assert_eq!(global_only.domains, vec!["docs"]);
    assert_eq!(global_only.invocation, SkillInvocationMode::Auto);
    assert_eq!(global_only.required_tools, vec!["read", "grep"]);
    assert_eq!(global_only.restricted_tools, Some(vec!["read".to_owned()]));
    assert_eq!(global_only.context_mode, SkillContextMode::Fork);
    assert!(!global_only.readonly);

    // 已信任工作区：仅 .agents/skills 生效并覆盖全局同名技能，.zach/skills 与 .claude/skills 均不被发现
    let trusted = discover_skills(Some(&cfg), Some(&ws), true);
    assert!(trusted.diagnostics.is_empty(), "{:?}", trusted.diagnostics);
    let shared = trusted
        .skills
        .iter()
        .find(|s| s.id == "shared-skill")
        .unwrap();
    assert_eq!(shared.source, AssetSource::Workspace);
    assert_eq!(shared.description, "Agents tier wins");
    assert_eq!(shared.source_path, ".agents/skills/shared-skill/SKILL.md");
    assert!(shared.readonly);

    assert!(trusted.skills.iter().all(|s| s.id != "zach-only"));
    assert!(trusted.skills.iter().all(|s| s.id != "claude-only"));
    assert!(trusted.skills.iter().all(|s| s.id != "zz-shared-alias"));
    let agent_only = trusted
        .skills
        .iter()
        .find(|s| s.id == "agent-only")
        .unwrap();
    assert_eq!(agent_only.invocation, SkillInvocationMode::ManualOnly);
    assert_eq!(
        trusted
            .skills
            .iter()
            .find(|s| s.id == "agents-vs-global")
            .unwrap()
            .source_path,
        ".agents/skills/agents-vs-global/SKILL.md"
    );
    let claude_vs_global = trusted
        .skills
        .iter()
        .find(|s| s.id == "claude-vs-global")
        .unwrap();
    assert_eq!(claude_vs_global.source, AssetSource::UserGlobal);
    assert_eq!(
        claude_vs_global.source_path,
        "skills/claude-vs-global/SKILL.md"
    );
}

#[test]
fn skill_discovery_blocks_escapes_and_malformed_zach_yaml() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");
    let outside = tmp.path().join("outside");
    let scratch = tmp.path().join("scratch");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&scratch).unwrap();
    write_file(
        &outside.join("SKILL.md"),
        "---\nname: evil\n---\nSECRET_OUTSIDE",
    );

    for bad_id in [
        "",
        "CON",
        "nul",
        "COM1",
        "../evil",
        "a/b",
        "my skill",
        &"a".repeat(65),
    ] {
        assert!(
            validate_skill_id(bad_id).is_err(),
            "应拒绝非法 ID `{bad_id}`"
        );
    }
    assert!(validate_skill_id("pr-review_01").is_ok());

    // 越界目录联接、悬空软链与非法 name 均必须被阻断
    create_dir_link(&cfg.join("skills/evil-dir"), &outside);
    create_dangling_link(&cfg.join("skills/dangling"), &scratch);
    write_file(
        &cfg.join("skills/bad-name/SKILL.md"),
        "---\nname: ../escape\ndescription: bad\n---\nBODY",
    );
    // 损坏的 zach.yaml 必须 fail-closed 忽略整个技能，绝不跳过安全收窄配置
    write_file(
        &cfg.join("skills/broken-zach/SKILL.md"),
        "---\nname: broken-zach\ndescription: ok\n---\nSHOULD_NOT_LOAD",
    );
    write_file(
        &cfg.join("skills/broken-zach/zach.yaml"),
        "restrictedTools: [unclosed",
    );
    // 超出 256 KiB 的 zach.yaml 必须 fail-closed，防止截断丢失尾部安全收窄配置
    write_file(
        &cfg.join("skills/huge-zach/SKILL.md"),
        "---\nname: huge-zach\ndescription: ok\n---\nSHOULD_NOT_LOAD",
    );
    write_file(
        &cfg.join("skills/huge-zach/zach.yaml"),
        &format!(
            "displayName: Huge\n{}\nrestrictedTools: [read]\n",
            "# padding\n".repeat(30_000)
        ),
    );
    // 同级目录下两个不同文件夹声明相同 id
    write_file(
        &cfg.join("skills/a-dup/SKILL.md"),
        "---\nname: dup-id\ndescription: first\n---\nFIRST",
    );
    write_file(
        &cfg.join("skills/b-dup/SKILL.md"),
        "---\nname: dup-id\ndescription: second\n---\nSECOND",
    );

    let report = discover_skills(Some(&cfg), None, false);
    assert_eq!(
        report
            .skills
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        vec!["dup-id"]
    );
    assert_eq!(report.skills[0].description, "first");
    assert!(report.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::PathEscapeBlocked
            && d.source_path.as_deref() == Some("skills/evil-dir")
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::PathEscapeBlocked
            && d.source_path.as_deref() == Some("skills/dangling")
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::FrontmatterParseError
            && d.source_path.as_deref() == Some("skills/bad-name/SKILL.md")
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::FrontmatterParseError
            && d.source_path.as_deref() == Some("skills/broken-zach/zach.yaml")
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::FileReadCapped
            && d.source_path.as_deref() == Some("skills/huge-zach/zach.yaml")
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::FrontmatterParseError
            && d.source_path.as_deref() == Some("skills/huge-zach/zach.yaml")
    }));
    assert!(report.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::SkillIdConflict
            && d.source_path.as_deref() == Some("skills/b-dup/SKILL.md")
    }));
}

#[test]
fn l1_index_filters_required_tools_and_preserves_cache_prefix() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");

    write_file(
        &cfg.join("presets/narrow.md"),
        "---\nname: 窄技能预设\nallowedTools:\n  - read\n  - grep\nallowedSkills:\n  - ready-skill\n  - missing-dep-skill\n---\nPreset body.",
    );
    write_file(
        &cfg.join("skills/ready-skill/SKILL.md"),
        "---\nname: ready-skill\ndescription: Ready summary\nmetadata:\n  displayName: 就绪技能\n  requiredTools: [read]\n---\nL2_SECRET_READY_BODY",
    );
    write_file(
        &cfg.join("skills/missing-dep-skill/SKILL.md"),
        "---\nname: missing-dep-skill\ndescription: Needs exec\nmetadata:\n  requiredTools: [exec]\n---\nL2_SECRET_MISSING_BODY",
    );
    write_file(
        &cfg.join("skills/excluded-skill/SKILL.md"),
        "---\nname: excluded-skill\ndescription: Not in preset\nmetadata:\n  requiredTools: [exec]\n---\nL2_EXCLUDED_BODY",
    );

    let input = CompilePromptInput {
        app_config_dir: Some(cfg),
        preset_id: Some("narrow".to_owned()),
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    };

    let compiled_a = PromptCompiler::compile_with_skills(
        &input,
        &SkillCompileOptions {
            available_tools: vec!["read".to_owned(), "grep".to_owned()],
            explicit_skills: Vec::new(),
        },
    );
    let compiled_b = PromptCompiler::compile_with_skills(
        &input,
        &SkillCompileOptions {
            available_tools: vec!["read".to_owned(), "grep".to_owned(), "exec".to_owned()],
            explicit_skills: vec!["ready-skill".to_owned(), "excluded-skill".to_owned()],
        },
    );

    // 仅 ready-skill 入 L1 索引，绝不含 L2 正文
    assert_eq!(compiled_a.skills.len(), 1);
    assert_eq!(compiled_a.skills[0].id, "ready-skill");
    assert_eq!(compiled_a.hidden_skills.len(), 1);
    assert_eq!(compiled_a.hidden_skills[0].skill_id, "missing-dep-skill");
    assert_eq!(compiled_a.hidden_skills[0].missing_tools, vec!["exec"]);

    let sys_text = compiled_a.system.flatten_text();
    assert!(sys_text.contains("ready-skill"));
    assert!(sys_text.contains("就绪技能"));
    assert!(sys_text.contains("Ready summary"));
    assert!(!sys_text.contains("L2_SECRET_READY_BODY"));
    assert!(!sys_text.contains("missing-dep-skill"));
    assert!(!sys_text.contains("excluded-skill"));
    assert!(compiled_a.breakdown.skill_index_tokens > 0);

    // 缺失 requiredTools 产出 skill_missing_tools；未列入预设 allowedSkills 的技能不产生噪音诊断
    let missing_diags: Vec<_> = compiled_a
        .diagnostics
        .iter()
        .filter(|d| d.kind == PromptDiagnosticKind::SkillMissingTools)
        .collect();
    assert_eq!(missing_diags.len(), 1);
    assert_eq!(missing_diags[0].code, "skill_missing_tools");
    assert_eq!(
        missing_diags[0].source_path.as_deref(),
        Some("skills/missing-dep-skill/SKILL.md")
    );

    // explicit_skills 仅进 L3 dynamic_tail，不改变 static_blocks、session_blocks 与 cache_key；
    // 且 compiled_b 即使传入基线 exec 仍被预设 allowedTools 收窄，结果与 compiled_a 一致。
    assert_eq!(compiled_b.skills.len(), 1);
    assert_eq!(
        compiled_a.system.static_blocks,
        compiled_b.system.static_blocks
    );
    assert_eq!(
        compiled_a.system.session_blocks,
        compiled_b.system.session_blocks
    );
    assert_eq!(compiled_a.cache_key, compiled_b.cache_key);
    let tail_b = compiled_b.system.dynamic_text().unwrap();
    assert!(tail_b.contains("ready-skill"));
    assert!(!tail_b.contains("excluded-skill"));
}

#[test]
fn load_skill_enforces_manual_only_lru_and_bounded_read() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");

    write_file(
        &cfg.join("skills/alpha/SKILL.md"),
        "---\nname: alpha\ndescription: Alpha skill\nmetadata:\n  displayName: 技能甲\n---\nALPHA_L2_INSTRUCTIONS",
    );
    write_file(
        &cfg.join("skills/beta/SKILL.md"),
        "---\nname: beta\ndescription: Beta skill\n---\nBETA_L2_INSTRUCTIONS",
    );
    write_file(
        &cfg.join("skills/manual-only-skill/SKILL.md"),
        "---\nname: manual-only-skill\ndescription: Manual only\nmetadata:\n  invocation: manual_only\n---\nMANUAL_L2_SECRET",
    );
    write_file(
        &cfg.join("skills/huge-skill/SKILL.md"),
        &format!(
            "---\nname: huge-skill\ndescription: Huge\n---\n{}",
            "文".repeat(100_000)
        ),
    );

    let compiled = PromptCompiler::compile_with_skills(
        &CompilePromptInput {
            app_config_dir: Some(cfg),
            local_date: Some("2026-12-14".to_owned()),
            ..CompilePromptInput::default()
        },
        &SkillCompileOptions::default(),
    );
    let snapshot_before = compiled.system.clone();

    // 1. 未显式指定 manual-only-skill 时 load_skill 必须拒绝且不进 ActiveSkillsTracker
    let bundle_no_explicit =
        SkillRuntimeBundle::new(compiled.skills.clone(), Vec::new(), Vec::new());
    let load_tool = &bundle_no_explicit.load_skill_tool;
    assert_eq!(load_tool.capability(), ToolCapability::ReadOnly);
    assert!(
        load_tool
            .extract_paths(&json!({ "name": "alpha" }))
            .is_empty()
    );

    let manual_denied = call_tool(
        load_tool.as_ref(),
        TOOL_LOAD_SKILL,
        json!({ "name": "manual-only-skill" }),
    );
    assert!(manual_denied.is_error);
    assert!(!first_text(&manual_denied).contains("MANUAL_L2_SECRET"));
    assert!(!bundle_no_explicit.tracker.is_active("manual-only-skill"));

    // 未知参数或未授权技能拒绝
    assert!(
        call_tool(
            load_tool.as_ref(),
            TOOL_LOAD_SKILL,
            json!({ "name": "alpha", "extra": 1 }),
        )
        .is_error
    );
    assert!(
        call_tool(
            load_tool.as_ref(),
            TOOL_LOAD_SKILL,
            json!({ "name": "missing" }),
        )
        .is_error
    );

    // 2. 显式指定 manual-only-skill 时允许加载，并验证 LRU 顺序与系统提示词零改写
    let bundle = SkillRuntimeBundle::new(
        compiled.skills,
        Vec::new(),
        vec!["manual-only-skill".to_owned()],
    );
    let load = &bundle.load_skill_tool;

    let ok_alpha = call_tool(load.as_ref(), TOOL_LOAD_SKILL, json!({ "name": "alpha" }));
    assert!(!ok_alpha.is_error);
    assert_eq!(first_text(&ok_alpha), "ALPHA_L2_INSTRUCTIONS");
    assert!(
        ok_alpha
            .display_text
            .as_deref()
            .is_some_and(|dt| dt.contains("技能甲"))
    );

    let ok_manual = call_tool(
        load.as_ref(),
        TOOL_LOAD_SKILL,
        json!({ "name": "manual-only-skill" }),
    );
    assert!(!ok_manual.is_error);
    assert_eq!(first_text(&ok_manual), "MANUAL_L2_SECRET");

    assert!(!call_tool(load.as_ref(), TOOL_LOAD_SKILL, json!({ "name": "beta" })).is_error);
    assert!(!call_tool(load.as_ref(), TOOL_LOAD_SKILL, json!({ "name": "alpha" })).is_error);
    assert_eq!(
        bundle.tracker.active_ids(),
        vec!["manual-only-skill", "beta", "alpha"]
    );
    assert_eq!(
        bundle.tracker.active_ids_most_recent_first(),
        vec!["alpha", "beta", "manual-only-skill"]
    );
    assert_eq!(compiled.system, snapshot_before);

    // 3. 超 256 KiB SKILL.md 截断保护
    let huge_out = call_tool(
        load.as_ref(),
        TOOL_LOAD_SKILL,
        json!({ "name": "huge-skill" }),
    );
    assert!(!huge_out.is_error);
    assert!(first_text(&huge_out).len() <= MAX_ASSET_FILE_READ_BYTES);
    assert!(first_text(&huge_out).contains("[truncated:"));

    // 4. 取消令牌提前取消时返回 CoreError::Cancelled
    let cancelled = CancelSource::new();
    cancelled.cancel();
    let cancel_err = block_on_ready(load.execute(
        ToolCallContext {
            session_id: "s".into(),
            step_index: 0,
            tool_use_id: "tu".into(),
            tool_name: TOOL_LOAD_SKILL.into(),
            arguments: json!({ "name": "alpha" }),
        },
        cancelled.token(),
        ToolProgress::noop(),
    ));
    assert_eq!(cancel_err, Err(CoreError::Cancelled));
}

fn setup_alpha_resource_fixture(
    cfg: &std::path::Path,
    outside: &std::path::Path,
    scratch: &std::path::Path,
) -> (bool, bool) {
    fs::create_dir_all(outside).unwrap();
    fs::create_dir_all(scratch).unwrap();
    write_file(&outside.join("secret.txt"), "TOP_SECRET_OUTSIDE");
    write_file(&cfg.join("skills/secret.txt"), "OUTSIDE_SKILL_DIR_SECRET");
    write_file(
        &cfg.join("skills/alpha/SKILL.md"),
        "---\nname: alpha\ndescription: Alpha skill\n---\nALPHA_L2_INSTRUCTIONS",
    );
    write_file(&cfg.join("skills/alpha/zach.yaml"), "displayName: Alpha\n");
    write_file(
        &cfg.join("skills/alpha/references/guide.md"),
        "GUIDE_OK_CONTENT",
    );
    write_file(
        &cfg.join("skills/alpha/references/sub/nested.md"),
        "NESTED_OK",
    );
    write_file(
        &cfg.join("skills/alpha/assets/template.txt"),
        "ASSET_OK_CONTENT",
    );
    write_file(
        &cfg.join("skills/alpha/references_evil/trap.txt"),
        "PREFIX_TRAP",
    );
    write_file(
        &cfg.join("skills/alpha/scripts/run.sh"),
        "#!/bin/sh\necho SECRET_SCRIPT",
    );
    write_file(
        &cfg.join("skills/alpha/references/huge.txt"),
        &"字".repeat(100_000),
    );
    fs::write(
        cfg.join("skills/alpha/references/binary.bin"),
        [0x89, b'P', b'N', b'G', 0x00, 0xFF, 0xFE],
    )
    .unwrap();
    create_dir_link(&cfg.join("skills/alpha/references/escape_dir"), outside);
    create_dangling_link(&cfg.join("skills/alpha/references/dangling"), scratch);
    let link_out = try_create_file_link(
        &cfg.join("skills/alpha/references/link.md"),
        &outside.join("secret.txt"),
    );
    let link_script = try_create_file_link(
        &cfg.join("skills/alpha/references/link_script.sh"),
        &cfg.join("skills/alpha/scripts/run.sh"),
    );
    (link_out, link_script)
}

#[test]
fn read_skill_resource_enforces_sandbox_whitelist_and_revocation() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");
    let outside = tmp.path().join("outside");
    let scratch = tmp.path().join("scratch");
    let (has_file_link_out, has_file_link_script) =
        setup_alpha_resource_fixture(&cfg, &outside, &scratch);

    let report = discover_skills(Some(&cfg), None, false);
    let bundle = SkillRuntimeBundle::new(report.skills, Vec::new(), Vec::new());
    let read_res = &bundle.read_skill_resource_tool;
    assert_eq!(read_res.capability(), ToolCapability::ReadOnly);
    assert!(
        read_res
            .extract_paths(&json!({ "skill": "alpha", "path": "references/guide.md" }))
            .is_empty()
    );

    // 未激活的技能直接拒绝读取资源
    let inactive = call_tool(
        read_res.as_ref(),
        TOOL_READ_SKILL_RESOURCE,
        json!({ "skill": "alpha", "path": "references/guide.md" }),
    );
    assert!(inactive.is_error);
    assert!(!first_text(&inactive).contains("GUIDE_OK_CONTENT"));

    // 激活后允许读取 references/ 与 assets/ 合法相对路径
    assert!(
        !call_tool(
            bundle.load_skill_tool.as_ref(),
            TOOL_LOAD_SKILL,
            json!({ "name": "alpha" })
        )
        .is_error
    );

    assert_eq!(
        first_text(&call_tool(
            read_res.as_ref(),
            TOOL_READ_SKILL_RESOURCE,
            json!({ "skill": "alpha", "path": "references/guide.md" }),
        )),
        "GUIDE_OK_CONTENT"
    );
    assert_eq!(
        first_text(&call_tool(
            read_res.as_ref(),
            TOOL_READ_SKILL_RESOURCE,
            json!({ "skill": "alpha", "path": "references/sub/nested.md" }),
        )),
        "NESTED_OK"
    );
    assert_eq!(
        first_text(&call_tool(
            read_res.as_ref(),
            TOOL_READ_SKILL_RESOURCE,
            json!({ "skill": "alpha", "path": "assets/template.txt" }),
        )),
        "ASSET_OK_CONTENT"
    );

    let abs_inside = cfg
        .join("skills/alpha/references/guide.md")
        .to_string_lossy()
        .into_owned();
    let mut blocked_paths = vec![
        "../secret.txt".to_owned(),
        "references/../../secret.txt".to_owned(),
        "/etc/passwd".to_owned(),
        abs_inside,
        "scripts/run.sh".to_owned(),
        "references/../scripts/run.sh".to_owned(),
        "SKILL.md".to_owned(),
        "zach.yaml".to_owned(),
        "references".to_owned(),
        "references_evil/trap.txt".to_owned(),
        "references/escape_dir/secret.txt".to_owned(),
        "references/dangling".to_owned(),
        "references/binary.bin".to_owned(),
    ];
    if has_file_link_out {
        blocked_paths.push("references/link.md".to_owned());
    }
    if has_file_link_script {
        blocked_paths.push("references/link_script.sh".to_owned());
    }

    for bad_path in blocked_paths {
        let out = call_tool(
            read_res.as_ref(),
            TOOL_READ_SKILL_RESOURCE,
            json!({ "skill": "alpha", "path": bad_path }),
        );
        assert!(out.is_error, "路径 `{bad_path}` 必须被拒绝");
        let msg = first_text(&out);
        assert!(!msg.contains("TOP_SECRET_OUTSIDE"));
        assert!(!msg.contains("OUTSIDE_SKILL_DIR_SECRET"));
        assert!(!msg.contains("SECRET_SCRIPT"));
        assert!(!msg.contains("ALPHA_L2_INSTRUCTIONS"));
        assert!(!msg.contains("GUIDE_OK_CONTENT"));
        assert!(!msg.contains("PREFIX_TRAP"));
    }

    let huge_out = call_tool(
        read_res.as_ref(),
        TOOL_READ_SKILL_RESOURCE,
        json!({ "skill": "alpha", "path": "references/huge.txt" }),
    );
    assert!(!huge_out.is_error);
    assert!(first_text(&huge_out).len() <= MAX_ASSET_FILE_READ_BYTES);
    assert!(first_text(&huge_out).contains("[truncated:"));

    // 撤销授权后（不再处于当前授权集合），即使曾活跃也不得读取资源
    let revoked = SkillRuntimeBundle::new(Vec::new(), vec!["alpha".to_owned()], Vec::new());
    assert!(revoked.tracker.active_ids().is_empty());
    assert!(
        call_tool(
            revoked.read_skill_resource_tool.as_ref(),
            TOOL_READ_SKILL_RESOURCE,
            json!({ "skill": "alpha", "path": "references/guide.md" }),
        )
        .is_error
    );
}

#[test]
fn skill_tool_restriction_hook_narrows_without_relaxing_and_protects_skill_tools() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");

    write_file(
        &cfg.join("skills/skill-a/SKILL.md"),
        "---\nname: skill-a\ndescription: A\nmetadata:\n  displayName: 技能A\n  restrictedTools: [read, grep]\n---\nA",
    );
    write_file(
        &cfg.join("skills/skill-b/SKILL.md"),
        "---\nname: skill-b\ndescription: B (unrestricted)\n---\nB",
    );
    write_file(
        &cfg.join("skills/skill-c/SKILL.md"),
        "---\nname: skill-c\ndescription: C\nmetadata:\n  displayName: 技能C\n  restrictedTools: [read, find]\n---\nC",
    );
    write_file(
        &cfg.join("skills/skill-d/SKILL.md"),
        "---\nname: skill-d\ndescription: D (empty list)\nmetadata:\n  restrictedTools: []\n---\nD",
    );

    let report = discover_skills(Some(&cfg), None, false);

    // 0. 未激活时不限制其他工具
    let bundle_idle = SkillRuntimeBundle::new(report.skills.clone(), Vec::new(), Vec::new());
    assert_eq!(
        call_before_tool(bundle_idle.hook().as_ref(), "write"),
        ToolHookDecision::Allow
    );

    // 1. 仅激活 A（restrictedTools: [read, grep]）
    let bundle_a = SkillRuntimeBundle::new(
        report.skills.clone(),
        vec!["skill-a".to_owned()],
        Vec::new(),
    );
    let hook_a: Arc<dyn Hook> = bundle_a.hook();
    assert_eq!(
        call_before_tool(hook_a.as_ref(), "read"),
        ToolHookDecision::Allow
    );
    assert_eq!(
        call_before_tool(hook_a.as_ref(), "grep"),
        ToolHookDecision::Allow
    );
    assert_eq!(
        call_before_tool(hook_a.as_ref(), TOOL_LOAD_SKILL),
        ToolHookDecision::Allow
    );
    assert_eq!(
        call_before_tool(hook_a.as_ref(), TOOL_READ_SKILL_RESOURCE),
        ToolHookDecision::Allow
    );
    match call_before_tool(hook_a.as_ref(), "write") {
        ToolHookDecision::Deny { reason } => {
            assert!(
                reason.contains("skill-a") && reason.contains("write"),
                "{reason}"
            );
        }
        other => panic!("预期 write 被拒绝，实际：{other:?}"),
    }
    assert!(matches!(
        call_before_tool(hook_a.as_ref(), "exec"),
        ToolHookDecision::Deny { .. }
    ));

    // 2. 激活 A + B（未声明）+ D（空列表）：既不收窄也不放宽，有效集合仍为 [read, grep]
    let bundle_abd = SkillRuntimeBundle::new(
        report.skills.clone(),
        vec![
            "skill-a".to_owned(),
            "skill-b".to_owned(),
            "skill-d".to_owned(),
        ],
        Vec::new(),
    );
    let hook_abd = bundle_abd.hook();
    assert_eq!(
        call_before_tool(hook_abd.as_ref(), "read"),
        ToolHookDecision::Allow
    );
    assert_eq!(
        call_before_tool(hook_abd.as_ref(), "grep"),
        ToolHookDecision::Allow
    );
    assert!(matches!(
        call_before_tool(hook_abd.as_ref(), "write"),
        ToolHookDecision::Deny { .. }
    ));

    // 3. 激活 A + C（A=[read, grep], C=[read, find]）：取交集 [read]
    let bundle_ac = SkillRuntimeBundle::new(
        report.skills,
        vec!["skill-a".to_owned(), "skill-c".to_owned()],
        Vec::new(),
    );
    let hook_ac = bundle_ac.hook();
    assert_eq!(
        call_before_tool(hook_ac.as_ref(), "read"),
        ToolHookDecision::Allow
    );
    assert_eq!(
        call_before_tool(hook_ac.as_ref(), TOOL_LOAD_SKILL),
        ToolHookDecision::Allow
    );
    assert_eq!(
        call_before_tool(hook_ac.as_ref(), TOOL_READ_SKILL_RESOURCE),
        ToolHookDecision::Allow
    );
    match call_before_tool(hook_ac.as_ref(), "grep") {
        ToolHookDecision::Deny { reason } => assert!(reason.contains("skill-c"), "{reason}"),
        other => panic!("预期 grep 被技能 C 收窄拒绝，实际：{other:?}"),
    }
    match call_before_tool(hook_ac.as_ref(), "find") {
        ToolHookDecision::Deny { reason } => assert!(reason.contains("skill-a"), "{reason}"),
        other => panic!("预期 find 被技能 A 收窄拒绝，实际：{other:?}"),
    }
    match call_before_tool(hook_ac.as_ref(), "write") {
        ToolHookDecision::Deny { reason } => {
            assert!(
                reason.contains("skill-a") && reason.contains("skill-c"),
                "{reason}"
            );
        }
        other => panic!("预期 write 同时命中两个拒绝原因，实际：{other:?}"),
    }
}
