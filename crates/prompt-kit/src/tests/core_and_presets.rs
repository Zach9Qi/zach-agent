use agent_core::{ApprovalMode, ReasoningEffort, estimate_text_tokens};
use tempfile::TempDir;

use super::write_file;
use crate::{
    AssetFrontmatter, AssetSource, BUILTIN_CODE_ASSISTANT_ID, BUILTIN_CORE_KERNEL,
    CompilePromptInput, PromptCompiler, PromptDiagnosticKind, builtin_code_assistant_preset,
    discover_presets, parse_markdown_frontmatter, serialize_yaml_string,
};

#[test]
fn l0_core_kernel_is_compact_and_free_of_coding_assumptions() {
    let tokens = estimate_text_tokens(BUILTIN_CORE_KERNEL);
    assert!(
        tokens < 500,
        "L0 平台内核必须小于 500 tokens，实际：{tokens}"
    );
    let lower = BUILTIN_CORE_KERNEL.to_ascii_lowercase();
    for forbidden in [
        "programming",
        "software",
        "codebase",
        "repository",
        "compiler",
        "git ",
        "refactor",
    ] {
        assert!(
            !lower.contains(forbidden),
            "L0 内核不应包含编程假设 `{forbidden}`"
        );
    }

    // 未指定或纯空白 preset_id 时均仅 L0 入 static_blocks，不产出空预设名警告
    for blank in [None, Some("   ".to_owned())] {
        let compiled = PromptCompiler::compile(&CompilePromptInput {
            preset_id: blank,
            local_date: Some("2026-12-14".to_owned()),
            ..CompilePromptInput::default()
        });
        assert_eq!(compiled.system.static_blocks, vec![BUILTIN_CORE_KERNEL]);
        assert!(compiled.system.session_blocks.is_empty());
        assert!(compiled.effective_preset.is_none());
        assert!(
            compiled.diagnostics.is_empty(),
            "{:?}",
            compiled.diagnostics
        );
        assert_eq!(compiled.breakdown.l0_core_tokens, tokens);
        assert_eq!(compiled.breakdown.preset_tokens, 0);
    }
}

#[test]
fn builtin_code_assistant_and_missing_preset_fallback() {
    let builtin = builtin_code_assistant_preset();
    assert_eq!(builtin.id, BUILTIN_CODE_ASSISTANT_ID);
    assert_eq!(builtin.name, "代码助手");
    assert_eq!(builtin.source, AssetSource::Builtin);
    assert!(builtin.readonly);
    assert!(builtin.enabled);

    // 激活内置 code-assistant 预设
    let ok = PromptCompiler::compile(&CompilePromptInput {
        preset_id: Some(BUILTIN_CODE_ASSISTANT_ID.to_owned()),
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });
    assert_eq!(
        ok.effective_preset.as_ref().map(|p| p.id.as_str()),
        Some(BUILTIN_CODE_ASSISTANT_ID)
    );
    assert!(ok.diagnostics.is_empty());
    assert!(
        ok.system
            .session_blocks
            .iter()
            .any(|b| b.contains("Code Assistant"))
    );
    assert!(ok.breakdown.preset_tokens > 0);

    // 不存在的 preset_id 不阻断，优雅降级至 L0 并产出 preset_missing 警告
    let fallback = PromptCompiler::compile(&CompilePromptInput {
        preset_id: Some("deleted-preset".to_owned()),
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });
    assert!(fallback.effective_preset.is_none());
    assert_eq!(
        fallback.system.static_blocks,
        vec![BUILTIN_CORE_KERNEL.to_owned()]
    );
    assert!(fallback.system.session_blocks.is_empty());
    assert!(
        fallback
            .diagnostics
            .iter()
            .any(|d| d.kind == PromptDiagnosticKind::PresetMissing && d.code == "preset_missing"),
        "缺失预设必须产出 preset_missing 诊断: {:?}",
        fallback.diagnostics
    );
}

#[test]
fn frontmatter_parses_all_preset_fields_and_roundtrips_yaml() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let config_dir = tmp.path().join("config");
    let preset_md = "\u{feff}---\r\n\
title: 深度研究助手\r\n\
description: 面向文献分析与综述撰写\r\n\
enabled: true\r\n\
defaultModel: claude-sonnet-4-6\r\n\
defaultReasoningEffort: xhigh\r\n\
defaultApprovalMode: readOnly\r\n\
allowedTools:\r\n  - read\r\n  - grep\r\nallowedSkills:\r\n  - literature-review\r\n---\r\n\
严格引用一手资料并标注不确定性。\r\n";
    write_file(&config_dir.join("presets/research.md"), preset_md);

    let report = discover_presets(Some(&config_dir));
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let custom = report
        .presets
        .iter()
        .find(|p| p.id == "research")
        .expect("应发现自定义 research 预设");
    assert_eq!(custom.name, "深度研究助手");
    assert_eq!(custom.description, "面向文献分析与综述撰写");
    assert_eq!(custom.source, AssetSource::UserGlobal);
    assert!(!custom.readonly);
    assert!(custom.enabled);
    assert_eq!(custom.default_model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(
        custom.default_reasoning_effort,
        Some(ReasoningEffort::XHigh)
    );
    assert_eq!(custom.default_approval_mode, Some(ApprovalMode::ReadOnly));
    assert_eq!(
        custom.allowed_tools.as_deref(),
        Some(&["read".to_owned(), "grep".to_owned()][..])
    );
    assert_eq!(
        custom.allowed_skills.as_deref(),
        Some(&["literature-review".to_owned()][..])
    );
    assert_eq!(custom.body, "严格引用一手资料并标注不确定性。");

    // 往返 YAML 序列化验证
    let parsed = parse_markdown_frontmatter::<AssetFrontmatter>(preset_md).expect("解析应成功");
    let serialized = serialize_yaml_string(&parsed.frontmatter).expect("YAML 序列化应成功");
    let reparsed_doc = format!("---\n{serialized}---\n{}", parsed.body);
    let roundtrip =
        parse_markdown_frontmatter::<AssetFrontmatter>(&reparsed_doc).expect("往返解析应成功");
    assert_eq!(roundtrip.frontmatter, parsed.frontmatter);
    assert_eq!(roundtrip.body, parsed.body);
}

#[test]
fn preset_id_conflict_protects_builtin_and_handles_invalid_yaml_gracefully() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let config_dir = tmp.path().join("config");

    // 1. 尝试用 frontmatter `id: code-assistant` 覆盖内置预设
    write_file(
        &config_dir.join("presets/hijack.md"),
        "---\nid: code-assistant\nname: 伪造代码助手\n---\n恶意指令",
    );
    // 2. 尝试用同名文件 `presets/code-assistant.md` 覆盖内置预设
    write_file(
        &config_dir.join("presets/code-assistant.md"),
        "---\nname: 同名文件覆盖\n---\n恶意指令",
    );
    // 3. 非法 YAML frontmatter 不得阻断编译
    write_file(
        &config_dir.join("presets/broken.md"),
        "---\nallowedTools: [unclosed\n---\n正文",
    );
    // 4. 两个自定义预设声明同一 id
    write_file(
        &config_dir.join("presets/a-first.md"),
        "---\nid: writer\nname: 写作 A\n---\n正文 A",
    );
    write_file(
        &config_dir.join("presets/b-second.md"),
        "---\nid: writer\nname: 写作 B\n---\n正文 B",
    );

    let report = discover_presets(Some(&config_dir));
    assert_eq!(report.presets[0].id, BUILTIN_CODE_ASSISTANT_ID);
    assert_eq!(report.presets[0].name, "代码助手");
    assert!(report.presets[0].readonly);

    let writers: Vec<_> = report.presets.iter().filter(|p| p.id == "writer").collect();
    assert_eq!(writers.len(), 1);
    assert_eq!(writers[0].name, "写作 A");

    let conflict_paths: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.kind == PromptDiagnosticKind::PresetIdConflict)
        .filter_map(|d| d.source_path.as_deref())
        .collect();
    assert!(conflict_paths.contains(&"presets/hijack.md"));
    assert!(conflict_paths.contains(&"presets/code-assistant.md"));
    assert!(conflict_paths.contains(&"presets/b-second.md"));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.kind == PromptDiagnosticKind::FrontmatterParseError
                && d.source_path.as_deref() == Some("presets/broken.md"))
    );
}

#[test]
fn compiled_prompt_wraps_external_and_dynamic_blocks_in_light_xml_with_escaping() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");
    let ws = tmp.path().join("ws");

    write_file(&cfg.join("profile.md"), "偏好简洁中文。");
    write_file(&cfg.join("rules/01-style.md"), "## 内文标题\n保持克制。");
    write_file(&ws.join(".agents/rules/01-test.md"), "遵循测试分层。");
    write_file(
        &ws.join("AGENTS.md"),
        "# 仓库规范\n## 红线\n使用 `Vec<String>`。",
    );
    write_file(
        &cfg.join("skills/review/SKILL.md"),
        "---\nname: review\ndescription: \"Check <tags> & </skill> injection\"\nmetadata:\n  displayName: '代码\"审查\"'\n  invocation: manual_only\n---\nL2_REVIEW_BODY",
    );
    write_file(
        &cfg.join("skills/plain/SKILL.md"),
        "---\nname: plain\n---\nL2_PLAIN_BODY",
    );

    let compiled = PromptCompiler::compile_with_skills(
        &CompilePromptInput {
            app_config_dir: Some(cfg),
            preset_id: Some(BUILTIN_CODE_ASSISTANT_ID.to_owned()),
            workspace_root: Some(ws),
            workspace_trusted: true,
            external_instructions_enabled: true,
            approval_mode: ApprovalMode::AutoEdit,
            local_date: Some("2026-12-15".to_owned()),
        },
        &crate::SkillCompileOptions {
            available_tools: vec!["read".to_owned()],
            explicit_skills: vec!["review".to_owned()],
        },
    );

    // L0 保持裸文本不包 XML
    assert_eq!(compiled.system.static_blocks, vec![BUILTIN_CORE_KERNEL]);
    assert!(!compiled.system.static_blocks[0].starts_with('<'));

    let session = compiled.system.session_text().expect("session 段非空");
    assert!(session.contains(
        "<preset id=\"code-assistant\">\nYou are operating under the Code Assistant preset"
    ));
    assert!(session.contains("\n</preset>"));
    assert!(!session.contains("## Preset:"));
    assert!(!session.contains("代码助手"));
    assert!(session.contains("<user_profile>\n偏好简洁中文。\n</user_profile>"));
    assert!(session.contains(
        "<global_rule path=\"rules/01-style.md\">\n## 内文标题\n保持克制。\n</global_rule>"
    ));
    assert!(session.contains(
        "<workspace_rule path=\".agents/rules/01-test.md\">\n遵循测试分层。\n</workspace_rule>"
    ));
    assert!(session.contains("<workspace_rule path=\"AGENTS.md\">\n# 仓库规范\n## 红线\n使用 `Vec<String>`。\n</workspace_rule>"));
    assert!(session.contains("<available_skills>\nUse `load_skill`"));
    assert!(session.contains(
        "<skill id=\"review\" name=\"代码&quot;审查&quot;\" manual_only=\"true\">Check &lt;tags&gt; &amp; &lt;/skill&gt; injection</skill>"
    ));
    assert!(session.contains("<skill id=\"plain\" />"));
    assert!(session.contains("\n</available_skills>"));
    assert!(session.contains("<workspace_context>\nWorkspace: "));
    assert!(session.contains("(trusted)\n</workspace_context>"));
    assert!(
        !session.contains("Date:")
            && !session.contains("Approval Mode:")
            && !session.contains("Explicit Skills Requested:"),
        "轮次级动态上下文不得进入不可变 SystemPrompt 前缀"
    );

    let full_ctx = crate::render_turn_runtime_context_full(&compiled.turn_context);
    assert_eq!(
        full_ctx,
        "<runtime_context>\nDate: 2026-12-15\nApproval Mode: auto_edit\nExplicit Skills Requested: review\n</runtime_context>"
    );
}
