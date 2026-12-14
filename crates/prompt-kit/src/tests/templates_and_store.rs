use std::collections::BTreeMap;
use std::fs;

use agent_core::{ApprovalMode, ReasoningEffort};
use tempfile::TempDir;

use super::{create_dir_link, try_create_file_link, write_file};
use crate::{
    AssetSource, BUILTIN_CODE_ASSISTANT_ID, CompilePromptInput, ExpandTemplateInput,
    PromptAssetError, PromptCompiler, PromptDiagnosticKind, SavePresetInput, SaveProfileInput,
    SaveRuleInput, SaveTemplateInput, SkillCompileOptions, TemplateArgSpec, clear_profile,
    delete_preset, delete_rule, delete_skill, delete_template, discover_global_rules,
    discover_global_templates, discover_presets, discover_profile, discover_templates,
    discover_workspace_templates, expand_template, expand_template_body, is_reserved_template_slug,
    read_profile, save_preset, save_profile, save_rule, save_template, set_rule_enabled,
    validate_asset_slug,
};

#[test]
fn template_discovery_priority_untrusted_isolation_and_reserved_slash_names() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");
    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    write_file(&outside.join("secret.md"), "SECRET_OUTSIDE_TEMPLATE");

    // 全局模板（含简写参数、完整参数、保留系统斜杠名、同级冲突与坏 YAML）
    write_file(
        &cfg.join("templates/translate.md"),
        "---\ntitle: 翻译润色\ndescription: 全球版描述\nargs:\n  - name: lang\n    label: 目标语言\n    defaultValue: 中文\n    required: true\n---\n全局={{date}}|{{input}}|{{lang}}",
    );
    write_file(
        &cfg.join("templates/global-only.md"),
        "---\ntitle: 简写参数\nargs: [tone]\n---\n风格={{tone}} 内容={{input}}",
    );
    write_file(
        &cfg.join("templates/compact.md"),
        "---\ntitle: 伪造压缩\n---\nHIJACK_COMPACT",
    );
    write_file(
        &cfg.join("templates/skill.md"),
        "---\ntitle: 伪造技能\n---\nHIJACK_SKILL",
    );
    write_file(
        &cfg.join("templates/hijack.md"),
        "---\nid: COMPACT\ntitle: 大写伪造\n---\nHIJACK_UPPER",
    );
    write_file(
        &cfg.join("templates/a-first.md"),
        "---\nid: dup-tpl\ntitle: First\n---\nFIRST",
    );
    write_file(
        &cfg.join("templates/b-second.md"),
        "---\nid: dup-tpl\ntitle: Second\n---\nSECOND",
    );
    write_file(
        &cfg.join("templates/broken.md"),
        "---\nargs: [unclosed\n---\nBROKEN",
    );
    create_dir_link(&cfg.join("templates/evil.md"), &outside);

    // 工作区模板（同名 translate 覆盖全局，另有一条仅工作区模板；.zach/templates 不再扫描）
    write_file(
        &ws.join(".agents/templates/translate.md"),
        "---\ntitle: 空间翻译\ndescription: 空间覆盖描述\nargs:\n  - name: lang\n    defaultValue: English\n---\n空间={{date}}|{{input}}|{{lang}}",
    );
    write_file(
        &ws.join(".agents/templates/ws-review.md"),
        "---\ntitle: PR 评审\n---\nSECRET_WS_TEMPLATE_MARKER {{input}}",
    );
    write_file(
        &ws.join(".zach/templates/legacy-zach.md"),
        "---\ntitle: 旧私有目录\n---\nIGNORED_LEGACY_ZACH_TEMPLATE",
    );

    // 1. 未信任或未绑定工作区：绝不扫描工作区模板
    assert!(
        discover_workspace_templates(None, true)
            .templates
            .is_empty()
    );
    assert!(
        discover_workspace_templates(Some(&ws), false)
            .templates
            .is_empty()
    );
    let untrusted = discover_templates(Some(&cfg), Some(&ws), false);
    assert!(
        !untrusted
            .templates
            .iter()
            .any(|t| t.id == "ws-review" || t.source == AssetSource::Workspace)
    );
    let tr_global = untrusted
        .templates
        .iter()
        .find(|t| t.id == "translate")
        .unwrap();
    assert_eq!(tr_global.source, AssetSource::UserGlobal);
    assert!(!tr_global.readonly);
    assert_eq!(tr_global.title, "翻译润色");
    assert_eq!(tr_global.args[0].default_value.as_deref(), Some("中文"));
    assert!(tr_global.args[0].required);

    let global_only = untrusted
        .templates
        .iter()
        .find(|t| t.id == "global-only")
        .unwrap();
    assert_eq!(global_only.args.len(), 1);
    assert_eq!(global_only.args[0].name, "tone");

    // 保留命令与冲突必须产出诊断并忽略
    for reserved in ["compact", "skill"] {
        assert!(!untrusted.templates.iter().any(|t| t.id == reserved));
    }
    let conflict_paths: Vec<_> = untrusted
        .diagnostics
        .iter()
        .filter(|d| d.kind == PromptDiagnosticKind::TemplateIdConflict)
        .filter_map(|d| d.source_path.as_deref())
        .collect();
    assert!(conflict_paths.contains(&"templates/compact.md"));
    assert!(conflict_paths.contains(&"templates/skill.md"));
    assert!(conflict_paths.contains(&"templates/hijack.md"));
    assert!(conflict_paths.contains(&"templates/b-second.md"));
    assert!(
        untrusted
            .diagnostics
            .iter()
            .any(|d| d.kind == PromptDiagnosticKind::FrontmatterParseError
                && d.source_path.as_deref() == Some("templates/broken.md"))
    );
    assert!(
        untrusted
            .diagnostics
            .iter()
            .any(|d| d.kind == PromptDiagnosticKind::PathEscapeBlocked
                && d.source_path.as_deref() == Some("templates/evil.md"))
    );

    // 2. 已信任工作区：空间级优先覆盖同 ID 全局模板，按 id 字典序排列
    let trusted = discover_templates(Some(&cfg), Some(&ws), true);
    let tr_ws = trusted
        .templates
        .iter()
        .find(|t| t.id == "translate")
        .unwrap();
    assert_eq!(tr_ws.source, AssetSource::Workspace);
    assert!(tr_ws.readonly);
    assert_eq!(tr_ws.title, "空间翻译");
    assert!(trusted.templates.iter().any(|t| t.id == "ws-review"));
    assert!(trusted.templates.iter().all(|t| t.id != "legacy-zach"));
    let ids: Vec<_> = trusted.templates.iter().map(|t| t.id.as_str()).collect();
    let mut sorted_ids = ids.clone();
    sorted_ids.sort_unstable();
    assert_eq!(ids, sorted_ids);

    // 3. 快捷模板绝不进入 PromptCompiler 产出的 SystemPrompt 与 L1 技能目录
    let compiled = PromptCompiler::compile_with_skills(
        &CompilePromptInput {
            app_config_dir: Some(cfg.clone()),
            workspace_root: Some(ws),
            workspace_trusted: true,
            local_date: Some("2026-12-14".to_owned()),
            ..CompilePromptInput::default()
        },
        &SkillCompileOptions::default(),
    );
    let system_text = compiled.system.flatten_text();
    for forbidden in [
        "空间翻译",
        "翻译润色",
        "SECRET_WS_TEMPLATE_MARKER",
        "HIJACK_COMPACT",
        "ws-review",
    ] {
        assert!(
            !system_text.contains(forbidden),
            "系统提示词泄露了 `{forbidden}`"
        );
    }
    assert!(compiled.skills.is_empty());
    assert!(
        discover_global_templates(Some(&cfg))
            .templates
            .iter()
            .all(|t| !t.readonly)
    );
}

#[test]
fn single_pass_template_expansion_prevents_injection_and_preserves_unknowns() {
    let body = "日期={{date}}\n内容={{input}}\n语言={{lang}}\n未知={{unknown}}";
    let mut args = BTreeMap::new();
    args.insert("lang".to_owned(), "Rust {{input}} {{date}}".to_owned());
    let expanded = expand_template_body(
        body,
        &ExpandTemplateInput {
            input: "请把 {{date}} 和 {{lang}} 当作字面量".to_owned(),
            date: Some("2026-12-14 23:59:59".to_owned()),
            args,
        },
    );
    assert_eq!(
        expanded,
        "日期=2026-12-14\n内容=请把 {{date}} 和 {{lang}} 当作字面量\n语言=Rust {{input}} {{date}}\n未知={{unknown}}"
    );

    // 畸形/嵌套/跨行括号边界与默认值回退
    let tpl = save_template(
        TempDir::new().unwrap().path(),
        &SaveTemplateInput {
            id: "tpl-defaults".to_owned(),
            title: "默认参数".to_owned(),
            description: String::new(),
            args: vec![TemplateArgSpec {
                name: "lang".to_owned(),
                default_value: Some("中文".to_owned()),
                ..TemplateArgSpec::default()
            }],
            body: "{{lang}}|{{bad {{input}}|{{line1\n{{date}}|{{empty: {{}}|{{ a b }}|{{unclosed"
                .to_owned(),
        },
    )
    .unwrap();
    let out = expand_template(
        &tpl,
        &ExpandTemplateInput {
            input: "OK".to_owned(),
            date: Some("2026-12-14".to_owned()),
            args: BTreeMap::new(),
        },
    );
    assert_eq!(
        out,
        "中文|{{bad OK|{{line1\n2026-12-14|{{empty: {{}}|{{ a b }}|{{unclosed"
    );
}

#[test]
fn asset_store_rejects_invalid_slugs_reserved_names_and_builtin_mutation_without_disk_writes() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("cfg");

    for bad_id in [
        "",
        "../evil",
        "a/b",
        "a\\b",
        "CON",
        "con",
        "NUL",
        "PRN",
        "AUX",
        "COM1",
        "lpt9",
        "My Preset",
        "MyPreset",
        "-dash",
        "_under",
        "a.md",
        &"a".repeat(65),
    ] {
        assert!(matches!(
            validate_asset_slug(bad_id),
            Err(PromptAssetError::InvalidInput(_))
        ));
        assert!(matches!(
            save_preset(
                &cfg,
                &SavePresetInput {
                    id: bad_id.to_owned(),
                    name: "Bad".to_owned(),
                    description: String::new(),
                    enabled: true,
                    body: "Body".to_owned(),
                    default_model: None,
                    default_reasoning_effort: None,
                    default_approval_mode: None,
                    allowed_tools: None,
                    allowed_skills: None,
                },
            ),
            Err(PromptAssetError::InvalidInput(_))
        ));
        assert!(matches!(
            delete_preset(&cfg, bad_id),
            Err(PromptAssetError::InvalidInput(_))
        ));
        assert!(matches!(
            delete_rule(&cfg, bad_id),
            Err(PromptAssetError::InvalidInput(_))
        ));
        assert!(matches!(
            delete_template(&cfg, bad_id),
            Err(PromptAssetError::InvalidInput(_))
        ));
        assert!(matches!(
            delete_skill(&cfg, bad_id),
            Err(PromptAssetError::InvalidInput(_))
        ));
    }

    // 禁止写删内置 code-assistant
    assert!(matches!(
        save_preset(
            &cfg,
            &SavePresetInput {
                id: BUILTIN_CODE_ASSISTANT_ID.to_owned(),
                name: "篡改".to_owned(),
                description: String::new(),
                enabled: true,
                body: "EVIL".to_owned(),
                default_model: None,
                default_reasoning_effort: None,
                default_approval_mode: None,
                allowed_tools: None,
                allowed_skills: None,
            },
        ),
        Err(PromptAssetError::InvalidInput(_))
    ));
    assert!(matches!(
        delete_preset(&cfg, BUILTIN_CODE_ASSISTANT_ID),
        Err(PromptAssetError::InvalidInput(_))
    ));

    // 禁止保存保留系统斜杠命令模板
    for reserved in ["compact", "skill", "COMPACT", "SKILL"] {
        assert!(is_reserved_template_slug(reserved));
        assert!(matches!(
            save_template(
                &cfg,
                &SaveTemplateInput {
                    id: reserved.to_owned(),
                    title: "禁止".to_owned(),
                    description: String::new(),
                    args: Vec::new(),
                    body: "EVIL".to_owned(),
                },
            ),
            Err(PromptAssetError::InvalidInput(_))
        ));
    }

    // 上述所有失败路径均不得在磁盘创建配置目录
    assert!(!cfg.exists());
}

#[test]
fn asset_store_atomic_crud_roundtrip_and_symlink_delete_protection() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("config");
    let outside = tmp.path().join("outside_victim");
    fs::create_dir_all(&outside).unwrap();
    write_file(&outside.join("important.txt"), "DO_NOT_DELETE");

    // 1. profile.md 读取、覆写与清空（含正文内 `---` 分隔线无损往返）
    assert_eq!(read_profile(&cfg).unwrap(), None);
    assert!(!cfg.exists());
    let saved_profile = save_profile(
        &cfg,
        &SaveProfileInput {
            enabled: true,
            body: "---\n偏好使用简洁中文。\n---\n结论先行。".to_owned(),
        },
    )
    .unwrap();
    let read_back = read_profile(&cfg).unwrap().unwrap();
    assert_eq!(read_back, saved_profile);
    assert_eq!(discover_profile(Some(&cfg)).profile, Some(saved_profile));
    save_profile(
        &cfg,
        &SaveProfileInput {
            enabled: false,
            body: "已禁用画像".to_owned(),
        },
    )
    .unwrap();
    assert!(!read_profile(&cfg).unwrap().unwrap().enabled);
    assert!(clear_profile(&cfg).unwrap());
    assert!(!clear_profile(&cfg).unwrap());
    assert_eq!(read_profile(&cfg).unwrap(), None);

    // 2. presets/<id>.md 增改删与完整字段往返（含 Some([]) vs None 区分）
    let saved_preset = save_preset(
        &cfg,
        &SavePresetInput {
            id: "researcher_01".to_owned(),
            name: "研究助手".to_owned(),
            description: "严谨引用来源".to_owned(),
            enabled: true,
            body: "引用原文出处。".to_owned(),
            default_model: Some("claude-sonnet-4-6".to_owned()),
            default_reasoning_effort: Some(ReasoningEffort::XHigh),
            default_approval_mode: Some(ApprovalMode::ReadOnly),
            allowed_tools: Some(vec!["read".to_owned(), "grep".to_owned()]),
            allowed_skills: Some(Vec::new()),
        },
    )
    .unwrap();
    let presets_report = discover_presets(Some(&cfg));
    assert!(presets_report.diagnostics.is_empty());
    let found_preset = presets_report
        .presets
        .iter()
        .find(|p| p.id == "researcher_01")
        .unwrap();
    assert_eq!(found_preset, &saved_preset);
    assert!(delete_preset(&cfg, "researcher_01").unwrap());
    assert!(!delete_preset(&cfg, "researcher_01").unwrap());

    // 3. rules/<id>.md 增改删与 enabled 开关更新（不丢其他字段；超大规则拒截断重写）
    let saved_rule = save_rule(
        &cfg,
        &SaveRuleInput {
            id: "rust-style".to_owned(),
            title: "Rust 风格".to_owned(),
            description: "禁止 unwrap".to_owned(),
            enabled: true,
            paths: vec!["crates/**/*.rs".to_owned()],
            body: "禁止生产代码使用 unwrap。".to_owned(),
        },
    )
    .unwrap();
    let toggled = set_rule_enabled(&cfg, "rust-style", false).unwrap();
    assert!(!toggled.enabled);
    assert_eq!(toggled.title, saved_rule.title);
    assert_eq!(toggled.description, saved_rule.description);
    assert_eq!(toggled.paths, saved_rule.paths);
    assert_eq!(toggled.body, saved_rule.body);
    assert_eq!(
        discover_global_rules(Some(&cfg)).rules,
        vec![toggled.clone()]
    );
    assert!(matches!(
        set_rule_enabled(&cfg, "missing-rule", true),
        Err(PromptAssetError::NotFound(_))
    ));
    write_file(&cfg.join("rules/huge-rule.md"), &"字".repeat(100_000));
    assert!(matches!(
        set_rule_enabled(&cfg, "huge-rule", false),
        Err(PromptAssetError::LimitExceeded(_))
    ));
    assert!(delete_rule(&cfg, "rust-style").unwrap());

    // 4. templates/<id>.md 增改删往返
    let saved_tpl = save_template(
        &cfg,
        &SaveTemplateInput {
            id: "summarize".to_owned(),
            title: "会议纪要".to_owned(),
            description: "提取决议与待办".to_owned(),
            args: vec![TemplateArgSpec {
                name: "owner".to_owned(),
                label: Some("负责人".to_owned()),
                description: None,
                default_value: Some("待定".to_owned()),
                required: true,
            }],
            body: "日期={{date}}\n负责人={{owner}}\n原文={{input}}".to_owned(),
        },
    )
    .unwrap();
    let discovered_tpl = discover_templates(Some(&cfg), None, false);
    assert!(discovered_tpl.diagnostics.is_empty());
    assert_eq!(discovered_tpl.templates, vec![saved_tpl]);
    assert!(delete_template(&cfg, "summarize").unwrap());

    // 5. skills/<id>/ 安全删除与软链逃逸防护
    write_file(
        &cfg.join("skills/real-skill/SKILL.md"),
        "---\nname: real-skill\n---\nOK",
    );
    write_file(&cfg.join("skills/real-skill/references/a.md"), "REF");
    assert!(delete_skill(&cfg, "real-skill").unwrap());
    assert!(!cfg.join("skills/real-skill").exists());

    create_dir_link(&cfg.join("skills/evil-link"), &outside);
    assert!(matches!(
        delete_skill(&cfg, "evil-link"),
        Err(PromptAssetError::SecurityViolation(_))
    ));
    assert_eq!(
        fs::read_to_string(outside.join("important.txt")).unwrap(),
        "DO_NOT_DELETE"
    );

    // 真实目录内部嵌套软链同样拒绝递归删除，保护外部目录
    write_file(
        &cfg.join("skills/nested-evil/SKILL.md"),
        "---\nname: nested-evil\n---\nOK",
    );
    create_dir_link(&cfg.join("skills/nested-evil/sub"), &outside);
    assert!(matches!(
        delete_skill(&cfg, "nested-evil"),
        Err(PromptAssetError::SecurityViolation(_))
    ));
    assert_eq!(
        fs::read_to_string(outside.join("important.txt")).unwrap(),
        "DO_NOT_DELETE"
    );

    // 若平台支持文件符号链接，亦校验资产文件写入/读取拒绝软链目标
    let file_link = cfg.join("rules/evil-file-link.md");
    if try_create_file_link(&file_link, &outside.join("important.txt")) {
        assert!(matches!(
            save_rule(
                &cfg,
                &SaveRuleInput {
                    id: "evil-file-link".to_owned(),
                    title: "Trap".to_owned(),
                    description: String::new(),
                    enabled: true,
                    paths: Vec::new(),
                    body: "OVERWRITE".to_owned(),
                },
            ),
            Err(PromptAssetError::SecurityViolation(_))
        ));
        assert_eq!(
            fs::read_to_string(outside.join("important.txt")).unwrap(),
            "DO_NOT_DELETE"
        );
    }

    // 任何常规子目录内均无残留 .tmp 临时文件
    for sub in ["presets", "rules", "templates"] {
        for entry in fs::read_dir(cfg.join(sub)).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".tmp"), "发现残留临时文件: {sub}/{name}");
        }
    }
}
