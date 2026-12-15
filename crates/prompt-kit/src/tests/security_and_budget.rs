use std::fs;

use agent_core::ApprovalMode;
use tempfile::TempDir;

use super::{create_dangling_link, create_dir_link, try_create_file_link, write_file};
use crate::{
    AssetSource, CompilePromptInput, GLOBAL_RULES_BUDGET_BYTES, MAX_ASSET_FILE_READ_BYTES,
    PromptCompiler, PromptDiagnosticKind, RuleDocument, SINGLE_RULE_BUDGET_BYTES,
    WORKSPACE_RULES_BUDGET_BYTES, discover_workspace_rules, truncate_utf8_to_bytes,
};

#[test]
fn untrusted_or_unbound_workspace_never_loads_workspace_rules() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let config_dir = tmp.path().join("config");
    let ws = tmp.path().join("ws");

    write_file(&config_dir.join("profile.md"), "称呼用户为工程师。");
    write_file(
        &config_dir.join("rules/01-global.md"),
        "全局规则：结论基于证据。",
    );
    write_file(&ws.join(".agents/rules/01-local.md"), "SECRET_AGENTS_RULE");
    write_file(&ws.join(".zach/rules/01-legacy.md"), "SECRET_ZACH_RULE");
    write_file(&ws.join("AGENTS.md"), "SECRET_AGENTS_MD");
    write_file(&ws.join("CLAUDE.md"), "SECRET_CLAUDE_MD");

    // 1. workspace_trusted == false 时零泄露
    let untrusted = PromptCompiler::compile(&CompilePromptInput {
        app_config_dir: Some(config_dir.clone()),
        workspace_root: Some(ws.clone()),
        workspace_trusted: false,
        external_instructions_enabled: true,
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });
    let joined_untrusted = untrusted.system.flatten_text();
    assert!(!joined_untrusted.contains("SECRET_AGENTS_RULE"));
    assert!(!joined_untrusted.contains("SECRET_ZACH_RULE"));
    assert!(!joined_untrusted.contains("SECRET_AGENTS_MD"));
    assert!(!joined_untrusted.contains("SECRET_CLAUDE_MD"));
    assert!(joined_untrusted.contains("全局规则：结论基于证据。"));
    assert_eq!(untrusted.breakdown.workspace_rules_tokens, 0);

    // 2. workspace_root == None 时即使 workspace_trusted == true 亦零泄露
    let unbound = discover_workspace_rules(None, true, true);
    assert!(unbound.rules.is_empty());
    assert!(unbound.diagnostics.is_empty());

    // 3. 已信任且关闭 external_instructions_enabled 时仅加载 .agents/rules/*.md，不加载 .zach/rules/*.md
    let trusted_no_ext = PromptCompiler::compile(&CompilePromptInput {
        app_config_dir: Some(config_dir.clone()),
        workspace_root: Some(ws.clone()),
        workspace_trusted: true,
        external_instructions_enabled: false,
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });
    let text_no_ext = trusted_no_ext.system.flatten_text();
    assert!(text_no_ext.contains("SECRET_AGENTS_RULE"));
    assert!(!text_no_ext.contains("SECRET_ZACH_RULE"));
    assert!(!text_no_ext.contains("SECRET_AGENTS_MD"));
    assert!(!text_no_ext.contains("SECRET_CLAUDE_MD"));

    // 4. 已信任且开启 external_instructions_enabled 时加载 .agents/rules/*.md 与 AGENTS.md，不加载 .zach/rules 与 CLAUDE.md
    let trusted_with_ext = PromptCompiler::compile(&CompilePromptInput {
        app_config_dir: Some(config_dir),
        workspace_root: Some(ws),
        workspace_trusted: true,
        external_instructions_enabled: true,
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });
    let text_ext = trusted_with_ext.system.flatten_text();
    assert!(text_ext.contains("SECRET_AGENTS_RULE"));
    assert!(!text_ext.contains("SECRET_ZACH_RULE"));
    assert!(text_ext.contains("SECRET_AGENTS_MD"));
    assert!(!text_ext.contains("SECRET_CLAUDE_MD"));
}

#[test]
fn symlink_escape_is_blocked_and_oom_cap_truncates_safely() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let config_dir = tmp.path().join("config");
    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("outside_secret");
    let scratch = tmp.path().join("scratch");
    fs::create_dir_all(&outside).expect("创建 outside 目录失败");
    fs::create_dir_all(&scratch).expect("创建 scratch 目录失败");
    write_file(&outside.join("id_rsa"), "PRIVATE_KEY_DO_NOT_LEAK");
    write_file(&outside.join("escaped_rule.md"), "ESCAPED_OUTSIDE_RULE");

    // 越界目录联接/软链与悬空链接均必须触发 path_escape_blocked（三平台无需特权稳定覆盖）
    create_dir_link(&ws.join("AGENTS.md"), &outside);
    create_dir_link(&config_dir.join("rules/evil.md"), &outside);
    create_dangling_link(&ws.join(".agents/rules/dangling.md"), &scratch);

    // 若当前平台允许文件符号链接，再额外覆盖文件级软链逃逸
    let file_link_path = ws.join(".agents/rules/evil_file.md");
    let tested_file_link = try_create_file_link(&file_link_path, &outside.join("id_rsa"));

    // 超过 256 KiB 的超大规则文件：受限读取器截断且绝不崩溃
    let huge_rule = "中".repeat(100_000); // 300,000 bytes > 256 KiB
    write_file(&ws.join(".agents/rules/huge.md"), &huge_rule);

    let compiled = PromptCompiler::compile(&CompilePromptInput {
        app_config_dir: Some(config_dir),
        workspace_root: Some(ws),
        workspace_trusted: true,
        external_instructions_enabled: true,
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });

    let full_text = compiled.system.flatten_text();
    assert!(!full_text.contains("PRIVATE_KEY_DO_NOT_LEAK"));
    assert!(!full_text.contains("ESCAPED_OUTSIDE_RULE"));

    let escaped_paths: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| {
            d.kind == PromptDiagnosticKind::PathEscapeBlocked && d.code == "path_escape_blocked"
        })
        .filter_map(|d| d.source_path.as_deref())
        .collect();
    assert!(escaped_paths.contains(&"AGENTS.md"), "{escaped_paths:?}");
    assert!(
        escaped_paths.contains(&"rules/evil.md"),
        "{escaped_paths:?}"
    );
    assert!(
        escaped_paths.contains(&".agents/rules/dangling.md"),
        "{escaped_paths:?}"
    );
    if tested_file_link {
        assert!(
            escaped_paths.contains(&".agents/rules/evil_file.md"),
            "{escaped_paths:?}"
        );
    }

    let capped = compiled
        .diagnostics
        .iter()
        .find(|d| {
            d.kind == PromptDiagnosticKind::FileReadCapped
                && d.source_path.as_deref() == Some(".agents/rules/huge.md")
        })
        .expect("超 256 KiB 文件必须产出 file_read_capped 诊断");
    assert_eq!(capped.original_bytes, Some(300_000));
    assert!(
        capped.kept_bytes.unwrap_or(u64::MAX) <= u64::try_from(MAX_ASSET_FILE_READ_BYTES).unwrap()
    );
}

#[test]
fn canonical_path_deduplication_prevents_double_injection_for_linked_rules() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let ws = tmp.path().join("ws");
    let agents_path = ws.join("AGENTS.md");
    let alias_path = ws.join(".agents/rules/alias.md");
    write_file(&agents_path, "UNIQUE_SHARED_INSTRUCTION_MARKER");

    if try_create_file_link(&alias_path, &agents_path) {
        let report = discover_workspace_rules(Some(&ws), true, true);
        assert_eq!(report.rules.len(), 1, "{:?}", report.rules);
        assert_eq!(report.rules[0].source_path, ".agents/rules/alias.md");
    } else {
        // 无文件软链特权的 Windows 上：验证目录联接路径规范化，并通过同真实路径去重加载覆盖工作区规则与 AGENTS.md 去重路径
        let ws_junction = tmp.path().join("ws_junction");
        create_dir_link(
            &ws_junction.join(".agents").join("rules"),
            &ws_junction.join("real_rules"),
        );
        write_file(
            &ws_junction.join("real_rules").join("shared.md"),
            "SHARED_DIR_RULE",
        );
        let report = discover_workspace_rules(Some(&ws_junction), true, false);
        assert_eq!(report.rules.len(), 1);

        let mut seen = std::collections::HashSet::new();
        let mut diags = Vec::new();
        let first = crate::discovery::load_rule_file(
            ".agents/rules/alias.md".to_owned(),
            &agents_path,
            AssetSource::Workspace,
            &mut seen,
            true,
            &mut diags,
        );
        let second = crate::discovery::load_rule_file(
            "AGENTS.md".to_owned(),
            &agents_path,
            AssetSource::Workspace,
            &mut seen,
            true,
            &mut diags,
        );
        assert!(first.is_some());
        assert!(second.is_none());
    }
}

#[test]
fn deterministic_order_utf8_layer_budgets_and_diagnostics() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let config_dir = tmp.path().join("config");
    let ws = tmp.path().join("ws");

    // 验证 UTF-8 多字节字符边界截断工具函数绝不 panic
    let sample = "中文边界测试".repeat(20);
    let sliced = truncate_utf8_to_bytes(&sample, 7);
    assert!(sliced.len() <= 7);
    assert_eq!(sliced, "中文");

    // 5 条全局规则：前 3 条累计 24570B，第 4 条仅剩 6B（保留 2 汉字），第 5 条剩余 0B（完全省略）
    write_file(&config_dir.join("rules/01-first.md"), &"甲".repeat(2_730)); // 8190 bytes
    write_file(&config_dir.join("rules/02-second.md"), &"乙".repeat(2_730)); // 8190 bytes
    write_file(&config_dir.join("rules/03-third.md"), &"丙".repeat(3_500)); // 10500 -> 8190 bytes
    write_file(&config_dir.join("rules/04-fourth.md"), &"丁".repeat(1_000)); // 3000 -> 6 bytes
    write_file(&config_dir.join("rules/05-fifth.md"), &"戊".repeat(1_000)); // 3000 -> 0 bytes

    // 空间层规则总计超 32 KiB
    for i in 1..=5 {
        write_file(
            &ws.join(format!(".agents/rules/0{i}-ws.md")),
            &"空".repeat(2_700), // 8100 bytes each -> 5 * 8100 = 40500 > 32768
        );
    }

    let compiled = PromptCompiler::compile(&CompilePromptInput {
        app_config_dir: Some(config_dir),
        workspace_root: Some(ws),
        workspace_trusted: true,
        external_instructions_enabled: false,
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });

    // 验证全局规则严格字典序与 24 KiB 总预算
    let global_sources: Vec<_> = compiled
        .sources
        .iter()
        .filter(|s| s.source == AssetSource::UserGlobal)
        .collect();
    assert_eq!(
        global_sources
            .iter()
            .map(|s| s.source_path.as_str())
            .collect::<Vec<_>>(),
        vec![
            "rules/01-first.md",
            "rules/02-second.md",
            "rules/03-third.md",
            "rules/04-fourth.md"
        ]
    );
    let global_kept_sum: u64 = global_sources.iter().map(|s| s.kept_bytes).sum();
    assert!(global_kept_sum <= u64::try_from(GLOBAL_RULES_BUDGET_BYTES).unwrap());
    assert!(
        global_sources
            .iter()
            .all(|s| s.kept_bytes <= u64::try_from(SINGLE_RULE_BUDGET_BYTES).unwrap())
    );

    // 验证空间规则 32 KiB 总预算
    let ws_kept_sum: u64 = compiled
        .sources
        .iter()
        .filter(|s| s.source == AssetSource::Workspace)
        .map(|s| s.kept_bytes)
        .sum();
    assert!(ws_kept_sum <= u64::try_from(WORKSPACE_RULES_BUDGET_BYTES).unwrap());

    // 验证截断诊断均含 source_path / original_bytes / kept_bytes
    let trunc_diags: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.kind == PromptDiagnosticKind::RuleTruncated)
        .collect();
    assert!(trunc_diags.iter().any(|d| {
        d.source_path.as_deref() == Some("rules/03-third.md")
            && d.original_bytes == Some(10_500)
            && d.kept_bytes.is_some_and(|k| k <= 8_192 && k > 0)
    }));
    assert!(trunc_diags.iter().any(|d| {
        d.source_path.as_deref() == Some("rules/04-fourth.md")
            && d.original_bytes == Some(3_000)
            && d.kept_bytes == Some(6)
    }));
    assert!(trunc_diags.iter().any(|d| {
        d.source_path.as_deref() == Some("rules/05-fifth.md")
            && d.original_bytes == Some(3_000)
            && d.kept_bytes == Some(0)
    }));
    assert!(trunc_diags.iter().any(|d| {
        d.source_path.as_deref() == Some(".agents/rules/05-ws.md")
            && d.original_bytes == Some(8_100)
            && d.kept_bytes.is_some_and(|k| k < 8_100)
    }));

    // 截断后仅剩前导空白的规则不得消耗剩余预算，后续紧凑规则仍可完整写入
    let ws_rules = vec![
        RuleDocument {
            id: "01".to_owned(),
            title: "01".to_owned(),
            description: String::new(),
            enabled: true,
            source: AssetSource::Workspace,
            source_path: ".agents/rules/01-lead-space.md".to_owned(),
            body: "    ABC".to_owned(),
            paths: Vec::new(),
        },
        RuleDocument {
            id: "02".to_owned(),
            title: "02".to_owned(),
            description: String::new(),
            enabled: true,
            source: AssetSource::Workspace,
            source_path: ".agents/rules/02-fit.md".to_owned(),
            body: "XYZ".to_owned(),
            paths: Vec::new(),
        },
    ];
    let (kept_ws, ws_diags) = crate::apply_rule_layer_budget(ws_rules, 8, 3, "工作区规则");
    assert_eq!(kept_ws.len(), 1);
    assert_eq!(kept_ws[0].rule.source_path, ".agents/rules/02-fit.md");
    assert_eq!(kept_ws[0].kept_body, "XYZ");
    assert_eq!(ws_diags.len(), 1);
    assert_eq!(ws_diags[0].kept_bytes, Some(0));
}

#[test]
fn turn_context_omits_time_of_day_keeps_system_immutable_and_emits_deltas_only_on_change() {
    use agent_core::{ContentBlock, Message, Role};

    let tmp = TempDir::new().expect("创建临时目录失败");
    let ws = tmp.path().join("project");
    fs::create_dir_all(&ws).expect("创建工作区失败");

    // 即使传入带时分秒的日期串与不同审批模式，SystemPrompt 两段保持完全字节一致
    let a = PromptCompiler::compile(&CompilePromptInput {
        preset_id: Some("code-assistant".to_owned()),
        workspace_root: Some(ws.clone()),
        workspace_trusted: true,
        approval_mode: ApprovalMode::FullAuto,
        local_date: Some("2026-12-14 23:59:59".to_owned()),
        ..CompilePromptInput::default()
    });
    let b = PromptCompiler::compile(&CompilePromptInput {
        preset_id: Some("code-assistant".to_owned()),
        workspace_root: Some(ws.join(".")),
        workspace_trusted: true,
        approval_mode: ApprovalMode::ReadOnly,
        local_date: Some("2026-12-15".to_owned()),
        ..CompilePromptInput::default()
    });
    let c = PromptCompiler::compile(&CompilePromptInput {
        preset_id: None,
        workspace_root: Some(ws),
        workspace_trusted: true,
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });

    assert_eq!(a.local_date, "2026-12-14");
    assert_eq!(a.turn_context.local_date, "2026-12-14");
    assert_eq!(a.turn_context.approval_mode, ApprovalMode::FullAuto);
    assert_eq!(
        a.system, b.system,
        "切换审批模式或跨日不得改变不可变 SystemPrompt，避免击穿整段历史前缀缓存"
    );
    let session = a.system.session_text().expect("session 段应含工作区上下文");
    assert!(session.contains("<workspace_context>"));
    assert!(session.contains("(trusted)"));
    assert!(!session.contains("23:59:59"));
    assert!(!session.contains("full_auto"));

    // 增量注入不变量：首轮全量 -> 同日同模式返回 None -> 仅切模式只发 Mode -> 仅跨日只发 Date -> 显式技能仅当轮输出
    let d1 = crate::render_turn_runtime_context_delta(&a.turn_context, &[])
        .expect("首轮无历史基线应注入完整运行时上下文");
    assert_eq!(
        d1,
        "<runtime_context>\nDate: 2026-12-14\nApproval Mode: full_auto\n</runtime_context>"
    );
    let mut history = vec![Message {
        role: Role::User,
        content: vec![
            ContentBlock::Text {
                text: "turn 1".into(),
            },
            ContentBlock::RuntimeContext { text: d1 },
        ],
    }];
    assert_eq!(
        crate::render_turn_runtime_context_delta(&a.turn_context, &history),
        None,
        "同日同审批模式且无显式技能点名时必须返回 None"
    );

    let mode_changed = crate::TurnRuntimeContext {
        local_date: "2026-12-14".into(),
        approval_mode: ApprovalMode::AutoEdit,
        explicit_skills: Vec::new(),
    };
    let d2 = crate::render_turn_runtime_context_delta(&mode_changed, &history)
        .expect("审批模式变化应仅输出 Approval Mode 增量行");
    assert_eq!(
        d2,
        "<runtime_context>\nApproval Mode: auto_edit\n</runtime_context>"
    );
    history.push(Message {
        role: Role::User,
        content: vec![
            ContentBlock::Text {
                text: "turn 2".into(),
            },
            ContentBlock::RuntimeContext { text: d2 },
        ],
    });
    // 跨历史多轮分别追踪最近 Date 与最近 Approval Mode
    assert_eq!(
        crate::render_turn_runtime_context_delta(&mode_changed, &history),
        None
    );

    let skill_turn = crate::TurnRuntimeContext {
        local_date: "2026-12-14".into(),
        approval_mode: ApprovalMode::AutoEdit,
        explicit_skills: vec!["review".into()],
    };
    let d3 = crate::render_turn_runtime_context_delta(&skill_turn, &history)
        .expect("显式技能点名应仅输出 Explicit Skills Requested 行");
    assert_eq!(
        d3,
        "<runtime_context>\nExplicit Skills Requested: review\n</runtime_context>"
    );
    history.push(Message {
        role: Role::User,
        content: vec![
            ContentBlock::Text {
                text: "turn 3".into(),
            },
            ContentBlock::RuntimeContext { text: d3 },
        ],
    });
    assert_eq!(
        crate::render_turn_runtime_context_delta(&mode_changed, &history),
        None,
        "显式技能下一轮恢复普通提问时不重复注入且不改写历史"
    );

    let next_day = crate::TurnRuntimeContext {
        local_date: "2026-12-15".into(),
        approval_mode: ApprovalMode::AutoEdit,
        explicit_skills: Vec::new(),
    };
    assert_eq!(
        crate::render_turn_runtime_context_delta(&next_day, &history).as_deref(),
        Some("<runtime_context>\nDate: 2026-12-15\n</runtime_context>")
    );

    assert_eq!(a.cache_key, b.cache_key);
    assert_eq!(a.system.normalized_cache_key(), Some(a.cache_key.as_str()));
    assert_ne!(a.cache_key, c.cache_key);

    // 验证 P4 条件规则路径匹配槽位与 CapabilityPack 枚举可用
    let cond = RuleDocument {
        id: "rust-only".to_owned(),
        title: "Rust".to_owned(),
        description: String::new(),
        enabled: true,
        source: AssetSource::CapabilityPack {
            pack_id: "rust-pack".to_owned(),
        },
        source_path: "rules/rust.md".to_owned(),
        body: "Use rustfmt.".to_owned(),
        paths: vec!["crates/**/*.rs".to_owned()],
    };
    assert!(cond.is_conditional());
    assert!(cond.matches_paths(&["crates/prompt-kit/src/lib.rs"]));
    assert!(!cond.matches_paths(&["src/App.tsx"]));
    assert_eq!(cond.source.scope_label(), "capability_pack");
}

#[test]
fn disabled_rules_broken_frontmatter_profile_truncation_and_markdown_hr_in_agents() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let config_dir = tmp.path().join("config");
    let ws = tmp.path().join("ws");

    // 1. profile.md 超 8 KiB 按 UTF-8 字符边界截断并记录 ProfileTruncated
    write_file(&config_dir.join("profile.md"), &"像".repeat(3_000)); // 9000 bytes
    // 2. enabled: false 规则不注入且不占预算
    write_file(
        &config_dir.join("rules/00-disabled.md"),
        &format!("---\nenabled: false\n---\n{}", "停".repeat(3_000)),
    );
    // 3. 破坏 YAML frontmatter 的规则产出 FrontmatterParseError，不阻断正常规则
    write_file(
        &config_dir.join("rules/01-broken.md"),
        "---\nenabled: [not_a_bool\n---\nIGNORED_BROKEN_RULE",
    );
    write_file(&config_dir.join("rules/02-good.md"), "VALID_GLOBAL_RULE");
    // 4. AGENTS.md 含普通 Markdown 分隔线 `---` 时不误判为坏 frontmatter
    write_file(
        &ws.join("AGENTS.md"),
        "---\n\n# Workspace Guide\n\n---\n\nAGENTS_MD_HR_OK",
    );

    let compiled = PromptCompiler::compile(&CompilePromptInput {
        app_config_dir: Some(config_dir),
        workspace_root: Some(ws),
        workspace_trusted: true,
        external_instructions_enabled: true,
        local_date: Some("2026-12-14".to_owned()),
        ..CompilePromptInput::default()
    });

    let text = compiled.system.flatten_text();
    assert!(text.contains("VALID_GLOBAL_RULE"));
    assert!(text.contains("AGENTS_MD_HR_OK"));
    assert!(!text.contains("停"));
    assert!(!text.contains("IGNORED_BROKEN_RULE"));

    assert!(compiled.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::ProfileTruncated
            && d.source_path.as_deref() == Some("profile.md")
            && d.original_bytes == Some(9_000)
            && d.kept_bytes.is_some_and(|k| k <= 8_192)
    }));
    assert!(compiled.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::FrontmatterParseError
            && d.source_path.as_deref() == Some("rules/01-broken.md")
    }));
    assert!(!compiled.diagnostics.iter().any(|d| {
        d.kind == PromptDiagnosticKind::FrontmatterParseError
            && d.source_path.as_deref() == Some("AGENTS.md")
    }));
}
