#![cfg(test)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::{
    BoxFuture, CancelToken, CommandArgSpec, CoreError, PathArgAccess, PathArgSpec, RiskLevel,
    SessionAlwaysScope, Tool, ToolCallContext, ToolDefinition, ToolHookDecision, ToolOutput,
    ToolPolicyMetadata, ToolProgress, ToolResultContent,
};
use approval_policy::{
    ApprovalPolicyEngine, CommandAnalyzer, PolicyConfig, PolicyEffect, PolicyRule, RuleMatcher,
    ShellSyntax, WorkspaceBoundary,
};
use serde_json::{Value, json};
use tool_fs::{TOOL_EDIT, TOOL_FIND, TOOL_GREP, TOOL_READ, TOOL_WRITE};
use tool_terminal::TOOL_EXEC;

use crate::dto::{BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto, IpcErrorCode};
use crate::policy_config::PersistentPolicyConfig;

use tool_terminal::ShellKind;

use super::assembly::build_policy_config_for_tools;
use super::{
    SafeCommandPrefix, SessionAlwaysGrant, SessionApprovalHook, SessionApprovalStore,
    WorkspaceRuntimeServices, build_default_policy_config, build_policy_config_from_settings,
    build_workspace_tools_and_engine_with_policy_and_tools,
    build_workspace_tools_and_engine_with_runtime_services, classify_safe_command_prefix_for,
    has_unquoted_redirection_or_wildcard_for, is_eligible_for_session_always,
    validate_always_upgrade,
};
use crate::test_support::test_shell;

/// 默认按 POSIX `/bin/sh` 快照授予与匹配；PowerShell 相关用例显式传 `ShellKind`。
const SH: Option<ShellKind> = Some(ShellKind::Sh);

fn temp_workspace(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "zach-agent-approval-unit-{tag}-{}-{id}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("创建临时工作区失败");
    dir
}

fn make_call(session_id: &str, tool_name: &str, arguments: Value) -> ToolCallContext {
    ToolCallContext {
        session_id: session_id.to_owned(),
        step_index: 0,
        tool_use_id: "call_1".to_owned(),
        tool_name: tool_name.to_owned(),
        arguments,
    }
}

fn classify_single(cmd_str: &str) -> Option<SafeCommandPrefix> {
    let analyzer = CommandAnalyzer::new(true);
    let analysis = analyzer.analyze(cmd_str);
    assert_eq!(
        analysis.simple_commands.len(),
        1,
        "单命令用例应拆出 1 条简单命令：{cmd_str}"
    );
    classify_safe_command_prefix_for(&analysis.simple_commands[0], ShellSyntax::Posix)
}

#[test]
fn safe_prefix_classifier_blocks_redirections_wildcards_forbidden_flags_and_non_whitelist() {
    // 允许的安全前缀
    assert_eq!(
        classify_single("git status"),
        Some(SafeCommandPrefix::GitStatus)
    );
    assert_eq!(
        classify_single("git status --short"),
        Some(SafeCommandPrefix::GitStatus)
    );
    assert_eq!(
        classify_single("git diff src/lib.rs"),
        Some(SafeCommandPrefix::GitDiff)
    );
    assert_eq!(
        classify_single("git log -n 5 --oneline"),
        Some(SafeCommandPrefix::GitLog)
    );
    assert_eq!(
        classify_single("cargo check --workspace"),
        Some(SafeCommandPrefix::CargoCheck)
    );
    assert_eq!(
        classify_single("cargo test -p agent-core"),
        Some(SafeCommandPrefix::CargoTest)
    );
    assert_eq!(
        classify_single("cargo clippy --workspace --all-targets -- -D warnings"),
        Some(SafeCommandPrefix::CargoClippy)
    );
    assert_eq!(
        classify_single("cargo fmt --check"),
        Some(SafeCommandPrefix::CargoFmtCheck)
    );
    assert_eq!(
        classify_single("cargo fmt --all -- --check"),
        Some(SafeCommandPrefix::CargoFmtCheck)
    );
    assert_eq!(
        classify_single("bun test src/test/design-tokens.test.ts"),
        Some(SafeCommandPrefix::BunTest)
    );
    assert_eq!(
        classify_single("bun run lint"),
        Some(SafeCommandPrefix::BunRunLint)
    );
    assert_eq!(
        classify_single("bun run typecheck"),
        Some(SafeCommandPrefix::BunRunTypecheck)
    );

    // 必须拦截的重定向、通配符、危险参数、包装器与白名单外命令
    for rejected in [
        "git status > .env",
        "git status >> .env",
        "git status 2>.env",
        "git status 1>.env",
        "git status <.env",
        "git status &>.env",
        "git status >&2",
        r"git status \> .env",
        "git diff /*",
        "git diff src/*.rs",
        "git diff src/lib.?s",
        "git diff --no-index /etc/passwd /dev/null",
        "git diff --ext-diff",
        "git diff --output=.env",
        "git diff --output .env",
        "git log --output=.env",
        "git log --output .env",
        "git -c core.pager=evil status",
        "git -C /etc status",
        "GIT_EXTERNAL_DIFF=evil git diff",
        "env git status",
        "cargo test --manifest-path=../evil/Cargo.toml",
        "cargo test --manifest-path ../evil/Cargo.toml",
        "cargo check --config build.rustc-wrapper=evil",
        "cargo clippy --config=net.offline=false",
        "cargo fmt",
        "cargo fmt --all",
        "cargo fmt --check --manifest-path=../other/Cargo.toml",
        "cargo fmt --check --emit=files",
        "bun run build",
        "bun run dev",
        "bun test --preload evil.js",
        "bun test --cwd /etc",
        "cat README.md",
        "ls -la",
        "rg secret",
        "git branch",
        "rm foo.txt",
    ] {
        assert_eq!(
            classify_single(rejected),
            None,
            "命令 `{rejected}` 绝不得展开为安全前缀白名单"
        );
    }

    let posix = ShellSyntax::Posix;
    assert!(has_unquoted_redirection_or_wildcard_for(
        "git status > .env",
        posix
    ));
    assert!(has_unquoted_redirection_or_wildcard_for(
        "git diff /*",
        posix
    ));
    assert!(!has_unquoted_redirection_or_wildcard_for(
        "git log --grep=\"hello world\"",
        posix
    ));
}

#[test]
fn explicit_ask_rule_cannot_be_upgraded_or_overridden_by_session_always() {
    let ws = temp_workspace("explicit-ask");
    let ws_str = ws.to_str().expect("UTF-8");
    let explicit_ask = PolicyRule {
        id: "explicit-ask-git-status".to_owned(),
        effect: PolicyEffect::ask(RiskLevel::Medium),
        matcher: RuleMatcher {
            tool_name: Some(TOOL_EXEC.to_owned()),
            workspace_boundary: WorkspaceBoundary::Any,
            path_pattern: None,
            command_pattern: Some("git status*".to_owned()),
        },
        reason: "组织策略要求每次人工确认 git status".to_owned(),
    };
    let engine = Arc::new(
        ApprovalPolicyEngine::new(build_default_policy_config(ws_str, &[explicit_ask]))
            .expect("初始化策略引擎失败"),
    );
    let store = Arc::new(SessionApprovalStore::new());
    // 即便内存已存在安全前缀规则，显式 Ask 仍不得被覆盖为 Allow。
    let _rb = store.insert_grant(
        "s1",
        ws_str,
        SessionAlwaysGrant::CommandTool {
            tool_name: TOOL_EXEC.to_owned(),
            shell: ShellKind::Sh,
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: vec!["git status".to_owned()],
        },
    );
    let hook = SessionApprovalHook::new(
        "s1".to_owned(),
        ws_str.to_owned(),
        Arc::clone(&engine),
        Arc::clone(&store),
        SH,
    );
    let call = make_call("s1", TOOL_EXEC, json!({ "command": "git status" }));
    assert!(matches!(
        hook.evaluate_decision(&call),
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::Medium,
            ..
        }
    ));
    let eval = engine.evaluate(&call);
    assert!(
        validate_always_upgrade(&engine, &call, &eval, SH).is_err(),
        "命中显式 Ask 的调用必须拒绝升级为 always"
    );

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn rollback_removes_only_newly_inserted_entries_and_preserves_existing() {
    let store = SessionApprovalStore::new();
    let ws = "/tmp/ws-rb";
    let _first = store.insert_grant(
        "s1",
        ws,
        SessionAlwaysGrant::CommandTool {
            tool_name: TOOL_EXEC.to_owned(),
            shell: ShellKind::Sh,
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: vec![],
        },
    );
    let second = store.insert_grant(
        "s1",
        ws,
        SessionAlwaysGrant::CommandTool {
            tool_name: TOOL_EXEC.to_owned(),
            shell: ShellKind::Sh,
            prefixes: vec![SafeCommandPrefix::GitStatus, SafeCommandPrefix::CargoTest],
            exact_commands: vec!["cat README.md".to_owned()],
        },
    );
    store.rollback(second);

    let guard = store.entries.lock().expect("lock");
    let entry = guard
        .get(&("s1".to_owned(), ws.to_owned()))
        .expect("既有条目必须保留");
    assert!(entry.allowed_command_prefixes.contains(&(
        TOOL_EXEC.to_owned(),
        ShellKind::Sh,
        SafeCommandPrefix::GitStatus
    )));
    assert!(!entry.allowed_command_prefixes.contains(&(
        TOOL_EXEC.to_owned(),
        ShellKind::Sh,
        SafeCommandPrefix::CargoTest
    )));
    assert!(!entry.exact_commands.contains(&(
        TOOL_EXEC.to_owned(),
        ShellKind::Sh,
        "cat README.md".to_owned()
    )));
}

fn ask_terminal_engine(ws_str: &str, syntax: ShellSyntax) -> Arc<ApprovalPolicyEngine> {
    let ask_terminal_policy = PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto {
            exec: BuiltinToolPolicyActionDto::Ask,
            ..BuiltinToolDefaultsDto::default()
        },
        ..PersistentPolicyConfig::default()
    };
    Arc::new(
        ApprovalPolicyEngine::new(
            build_policy_config_from_settings(ws_str, &ask_terminal_policy, &[])
                .with_command_syntax(syntax),
        )
        .expect("初始化策略引擎失败"),
    )
}

/// ADR-0022 第 4 节 / T-067 A1 绕过串 B1～B24 中针对已授权前缀的写法。
const POWERSHELL_PREFIX_BYPASSES: [&str; 20] = [
    r"git status \; Remove-Item -Recurse src",
    r#"git status "x\" ; Remove-Item -Recurse src ; #""#,
    "git status \"x\u{201c} ; Remove-Item -Recurse src ; \u{201d}\"",
    "git status 'x\u{2018} ; Remove-Item -Recurse src ; \u{2019}'",
    "git status @(Remove-Item -Recurse src)",
    "git status $(Remove-Item -Recurse src)",
    "git status \"$(Remove-Item -Recurse src)\"",
    "git log --format=`\"%H`\"",
    "git status && Remove-Item -Recurse src",
    "git status --% ; Remove-Item -Recurse src",
    "git status # ; Remove-Item -Recurse src",
    "git log --grep=$env:USERNAME",
    "git status @args",
    "git status\nRemove-Item -Recurse src",
    r#"git diff '--src-prefix=a "b --output=.env'"#,
    r"git diff 'a b\' ' --output=.env'",
    r#"git log '--grep=a "b --output=.env'"#,
    r"bun test -r.\evil.js",
    "cargo test --manifest-path../evil/Cargo.toml",
    "git diff --output.env",
];

#[test]
fn outer_command_group_and_powershell_quoting_differentials_cannot_bypass_session_always() {
    let ws = temp_workspace("bypass-guards");
    let ws_str = ws.to_str().expect("UTF-8");
    let store = Arc::new(SessionApprovalStore::new());
    for shell in [ShellKind::Sh, ShellKind::Pwsh] {
        let _rb = store.insert_grant(
            "s1",
            ws_str,
            SessionAlwaysGrant::CommandTool {
                tool_name: TOOL_EXEC.to_owned(),
                shell,
                prefixes: vec![
                    SafeCommandPrefix::GitStatus,
                    SafeCommandPrefix::GitDiff,
                    SafeCommandPrefix::GitLog,
                    SafeCommandPrefix::BunTest,
                    SafeCommandPrefix::CargoTest,
                ],
                exact_commands: vec!["cat README.md".to_owned()],
            },
        );
    }

    for shell in [ShellKind::Sh, ShellKind::Pwsh] {
        let engine = ask_terminal_engine(ws_str, shell.syntax());
        let term_meta = engine.tool_metadata(TOOL_EXEC);

        // 1. 外层命令组剥离 + 尾部重定向：任何 shell 一律拦截（不得命中安全前缀或精确规则）。
        for group_bypass in [
            "(git status) > .env",
            "{ git status; } > .env",
            "{ git diff; } > .env",
            "(cat README.md) > .env",
            "(git status)",
            "git status | (cat README.md) > .env",
            r#"git status \" > .env \""#,
            r"git status \' > .env \'",
        ] {
            let call = make_call("s1", TOOL_EXEC, json!({ "command": group_bypass }));
            let eval = engine.evaluate(&call);
            assert!(
                !store.matches("s1", ws_str, &term_meta, &call, &eval, Some(shell)),
                "{shell:?} 必须拦截外层命令组/转义绕过 `{group_bypass}`"
            );
            if let Ok(SessionAlwaysGrant::CommandTool {
                prefixes,
                exact_commands,
                ..
            }) = validate_always_upgrade(&engine, &call, &eval, Some(shell))
            {
                assert!(
                    prefixes.is_empty(),
                    "`{group_bypass}` 绝不得提升出任何安全前缀：{prefixes:?}"
                );
                assert_eq!(exact_commands, vec![group_bypass.trim().to_owned()]);
            }
        }

        // 2. 合法无害命令在对应 shell 下正常命中。
        let safe_cmds: &[&str] = match shell {
            ShellKind::Sh => &[
                "git status --short",
                "git status \"src/hello world.txt\"",
                "git status && git diff src/lib.rs",
                "cat README.md",
            ],
            _ => &[
                "git status --short",
                "git status \"src/hello world.txt\"",
                "git status 'x & whoami'",
                r"git diff src\lib.rs",
                "cat README.md",
            ],
        };
        for safe_cmd in safe_cmds {
            let call = make_call("s1", TOOL_EXEC, json!({ "command": safe_cmd }));
            let eval = engine.evaluate(&call);
            assert!(
                store.matches("s1", ws_str, &term_meta, &call, &eval, Some(shell)),
                "{shell:?} 合法命令 `{safe_cmd}` 应命中始终允许"
            );
        }
    }

    // 3. PowerShell 语法下，已存 GitStatus/GitDiff/GitLog/BunTest/CargoTest 前缀对绕过串一律不命中。
    let ps_engine = ask_terminal_engine(ws_str, ShellSyntax::PowerShell);
    let term_meta = ps_engine.tool_metadata(TOOL_EXEC);
    for bypass in POWERSHELL_PREFIX_BYPASSES {
        let call = make_call("s1", TOOL_EXEC, json!({ "command": bypass }));
        let eval = ps_engine.evaluate(&call);
        assert!(
            !store.matches(
                "s1",
                ws_str,
                &term_meta,
                &call,
                &eval,
                Some(ShellKind::Pwsh)
            ),
            "PowerShell 绕过串 `{bypass}` 不得命中已存安全前缀"
        );
    }

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn powershell_always_upgrade_grants_only_exact_literal_for_quoting_bypasses() {
    let ws = temp_workspace("ps-upgrade");
    let ws_str = ws.to_str().expect("UTF-8");
    let engine = ask_terminal_engine(ws_str, ShellSyntax::PowerShell);
    for bypass in [
        r#"git status "x\" ; Remove-Item -Recurse src ; #""#,
        r#"git diff '--src-prefix=a "b --output=.env'"#,
    ] {
        let call = make_call("s1", TOOL_EXEC, json!({ "command": bypass }));
        let eval = engine.evaluate(&call);
        let grant = validate_always_upgrade(&engine, &call, &eval, Some(ShellKind::Pwsh))
            .expect("中风险命令应允许精确字面授权");
        assert_eq!(
            grant,
            SessionAlwaysGrant::CommandTool {
                tool_name: TOOL_EXEC.to_owned(),
                shell: ShellKind::Pwsh,
                prefixes: Vec::new(),
                exact_commands: vec![bypass.to_owned()],
            },
            "`{bypass}` 在 PowerShell 语法下只能得到精确字面授权"
        );
    }
    // 无可用 shell 时命令工具不可升级。
    let call = make_call("s1", TOOL_EXEC, json!({ "command": "git status" }));
    let eval = engine.evaluate(&call);
    assert!(validate_always_upgrade(&engine, &call, &eval, None).is_err());

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn session_command_rules_bind_shell_kind_across_passive_shell_switches() {
    let ws = temp_workspace("shell-binding");
    let ws_str = ws.to_str().expect("UTF-8");
    let engine = ask_terminal_engine(ws_str, ShellSyntax::PowerShell);
    let store = Arc::new(SessionApprovalStore::new());

    let git_status = make_call("s1", TOOL_EXEC, json!({ "command": "git status" }));
    let npm_build = make_call("s1", TOOL_EXEC, json!({ "command": "npm run build" }));
    for call in [&git_status, &npm_build] {
        let eval = engine.evaluate(call);
        let grant = validate_always_upgrade(&engine, call, &eval, Some(ShellKind::Pwsh))
            .expect("Pwsh 轮次应允许升级始终允许");
        let _rb = store.insert_grant("s1", ws_str, grant);
    }

    let hook_for = |shell: ShellKind| {
        SessionApprovalHook::new(
            "s1".to_owned(),
            ws_str.to_owned(),
            Arc::clone(&engine),
            Arc::clone(&store),
            Some(shell),
        )
    };

    // 授予轮次（Pwsh）命中：安全前缀与精确字面规则。
    for call in [&git_status, &npm_build] {
        assert_eq!(
            hook_for(ShellKind::Pwsh).evaluate_decision(call),
            ToolHookDecision::Allow
        );
    }
    // pwsh 被卸载、下一轮自动回落 Windows PowerShell 5.1：两条规则都不命中，规则不被删除。
    for call in [&git_status, &npm_build] {
        assert!(matches!(
            hook_for(ShellKind::WindowsPowerShell).evaluate_decision(call),
            ToolHookDecision::RequireApproval { .. }
        ));
    }
    assert!(store.has_any_for_session("s1"), "被动切换不得删除会话规则");
    // 重新安装 pwsh、下一轮解析回 Pwsh：两条规则重新命中。
    for call in [&git_status, &npm_build] {
        assert_eq!(
            hook_for(ShellKind::Pwsh).evaluate_decision(call),
            ToolHookDecision::Allow
        );
    }
    // 本轮无可用 shell：命令规则一律不命中。
    let no_shell_hook = SessionApprovalHook::new(
        "s1".to_owned(),
        ws_str.to_owned(),
        Arc::clone(&engine),
        Arc::clone(&store),
        None,
    );
    assert!(matches!(
        no_shell_hook.evaluate_decision(&git_status),
        ToolHookDecision::RequireApproval { .. }
    ));

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn default_policy_config_registers_builtin_metadata_and_keeps_default_command_inspection_on() {
    let ws = temp_workspace("builtin-meta");
    let ws_str = ws.to_str().expect("UTF-8 路径");
    let cfg = build_default_policy_config(ws_str, &[]);
    assert!(
        cfg.inspect_default_command_keys,
        "移除 inspect_default_command_keys = false 补丁后默认必须保持 true 以保护未声明外部工具"
    );
    assert!(cfg.inspect_default_path_keys);
    for name in [TOOL_READ, TOOL_WRITE, TOOL_EDIT, TOOL_GREP, TOOL_FIND] {
        let meta = cfg.tool_metadata.get(name).expect("缺少内置文件工具元数据");
        assert!(meta.declared);
        assert_eq!(meta.path_args.len(), 1);
        assert_eq!(meta.path_args[0].key, "path");
        if matches!(name, TOOL_GREP | TOOL_FIND) {
            assert!(!meta.path_args[0].required);
            assert_eq!(meta.path_args[0].default_value.as_deref(), Some("."));
        } else {
            assert!(meta.path_args[0].required);
        }
        assert!(meta.command_args.is_empty());
        assert_eq!(meta.session_always, SessionAlwaysScope::WorkspacePath);
    }
    let term_meta = cfg
        .tool_metadata
        .get(TOOL_EXEC)
        .expect("缺少内置终端工具元数据");
    assert!(term_meta.declared);
    assert_eq!(term_meta.session_always, SessionAlwaysScope::CommandPrefix);

    let engine = ApprovalPolicyEngine::new(cfg).expect("策略引擎初始化失败");
    for (tool, args) in [
        (TOOL_READ, json!({ "path": "README.md" })),
        (TOOL_FIND, json!({ "path": "." })),
        (TOOL_FIND, json!({})),
        (TOOL_GREP, json!({ "pattern": "foo" })),
        (TOOL_WRITE, json!({ "path": "out.txt", "content": "ok" })),
        (
            TOOL_EDIT,
            json!({ "path": "out.txt", "edits": [{ "old": "a", "new": "b" }] }),
        ),
        (TOOL_EXEC, json!({ "command": "git status" })),
    ] {
        assert_eq!(
            engine.evaluate(&make_call("s1", tool, args)).decision,
            ToolHookDecision::Allow,
            "默认策略下工作区内内置工具 `{tool}` 应默认允许"
        );
    }
    assert!(matches!(
        engine
            .evaluate(&make_call(
                "s1",
                TOOL_EXEC,
                json!({ "command": "rm -rf /" })
            ))
            .decision,
        ToolHookDecision::Deny { .. }
    ));
    let eval = engine.evaluate(&make_call("s1", TOOL_READ, json!({})));
    assert!(
        matches!(eval.decision, ToolHookDecision::Deny { .. }),
        "read 缺少必需 path 字段时必须硬拒绝 Deny，实际：{:?}",
        eval.decision
    );

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn metadata_driven_session_always_supports_custom_declared_and_pure_tools_and_blocks_undeclared() {
    let ws = temp_workspace("metadata-driven");
    let ws_str = ws.to_str().expect("UTF-8 路径");

    let cfg = PolicyConfig::new(ws_str)
        .with_tool_metadata(
            "custom_file_tool",
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("file", PathArgAccess::Write)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        )
        .with_tool_metadata(
            "pure_calc",
            ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName),
        )
        .with_tool_metadata(
            "custom_shell_a",
            ToolPolicyMetadata::declared(
                Vec::new(),
                vec![CommandArgSpec::required("cmd_line")],
                SessionAlwaysScope::CommandPrefix,
            ),
        )
        .with_tool_metadata(
            "custom_shell_b",
            ToolPolicyMetadata::declared(
                Vec::new(),
                vec![CommandArgSpec::required("cmd_line")],
                SessionAlwaysScope::CommandPrefix,
            ),
        )
        .with_tool_metadata("undeclared_plugin", ToolPolicyMetadata::default());

    let engine = Arc::new(ApprovalPolicyEngine::new(cfg).expect("初始化策略引擎失败"));
    let store = Arc::new(SessionApprovalStore::new());
    let hook = SessionApprovalHook::new(
        "s1".to_owned(),
        ws_str.to_owned(),
        Arc::clone(&engine),
        Arc::clone(&store),
        SH,
    );

    // 1. 未声明外部工具 fail-closed：回退默认路径/命令检查，且即使工作区内安全调用也不可升级为 always
    let undeclared_cmd = make_call("s1", "undeclared_plugin", json!({ "command": "rm -rf /" }));
    assert!(matches!(
        engine.evaluate(&undeclared_cmd).decision,
        ToolHookDecision::Deny { .. }
    ));
    let undeclared_safe = make_call("s1", "undeclared_plugin", json!({ "path": "README.md" }));
    let undeclared_eval = engine.evaluate(&undeclared_safe);
    assert!(!is_eligible_for_session_always(
        &engine,
        &undeclared_safe,
        &undeclared_eval
    ));
    assert!(validate_always_upgrade(&engine, &undeclared_safe, &undeclared_eval, SH).is_err());

    // 2. 自定义 declared 路径工具（键名 `file`）携带无关 `"command"` 字段不误触命令规则，且支持 WorkspacePath 始终允许
    let custom_file_call = make_call(
        "s1",
        "custom_file_tool",
        json!({ "file": "notes.md", "command": "rm -rf /" }),
    );
    let custom_file_eval = engine.evaluate(&custom_file_call);
    assert!(custom_file_eval.command_analysis.is_none());
    let file_grant = validate_always_upgrade(&engine, &custom_file_call, &custom_file_eval, SH)
        .expect("工作区内自定义路径工具应允许升级 always");
    assert_eq!(
        file_grant,
        SessionAlwaysGrant::WorkspacePathTool("custom_file_tool".to_owned())
    );
    let _rb1 = store.insert_grant("s1", ws_str, file_grant);
    assert_eq!(
        hook.evaluate_decision(&custom_file_call),
        ToolHookDecision::Allow
    );

    // 3. 自定义纯工具（ToolName 作用域）在非高危审批后支持按工具名记入会话始终允许
    let calc_call = make_call("s1", "pure_calc", json!({ "expr": "2 + 2" }));
    let calc_eval = engine.evaluate(&calc_call);
    assert!(matches!(
        calc_eval.decision,
        ToolHookDecision::RequireApproval {
            risk_level: RiskLevel::Medium,
            ..
        }
    ));
    let calc_grant = validate_always_upgrade(&engine, &calc_call, &calc_eval, SH)
        .expect("纯工具应支持按 ToolName 升级始终允许");
    assert_eq!(
        calc_grant,
        SessionAlwaysGrant::ToolName("pure_calc".to_owned())
    );
    let _rb2 = store.insert_grant("s1", ws_str, calc_grant);
    assert_eq!(hook.evaluate_decision(&calc_call), ToolHookDecision::Allow);

    // 4. 两个 CommandPrefix 自定义工具授权彼此严格隔离，不发生跨工具泄漏
    let shell_a_call = make_call("s1", "custom_shell_a", json!({ "cmd_line": "git status" }));
    let shell_a_eval = engine.evaluate(&shell_a_call);
    let shell_a_grant = validate_always_upgrade(&engine, &shell_a_call, &shell_a_eval, SH)
        .expect("自定义命令工具应支持 CommandPrefix 升级");
    assert_eq!(
        shell_a_grant,
        SessionAlwaysGrant::CommandTool {
            tool_name: "custom_shell_a".to_owned(),
            shell: ShellKind::Sh,
            prefixes: vec![SafeCommandPrefix::GitStatus],
            exact_commands: Vec::new(),
        }
    );
    let _rb3 = store.insert_grant("s1", ws_str, shell_a_grant);
    assert_eq!(
        hook.evaluate_decision(&shell_a_call),
        ToolHookDecision::Allow
    );

    let shell_b_call = make_call("s1", "custom_shell_b", json!({ "cmd_line": "git status" }));
    assert!(
        matches!(
            hook.evaluate_decision(&shell_b_call),
            ToolHookDecision::RequireApproval { .. }
        ),
        "custom_shell_a 的命令始终允许绝不得泄漏到 custom_shell_b"
    );

    let _ = fs::remove_dir_all(&ws);
}

struct StubExtraTool {
    name: String,
    metadata: Option<ToolPolicyMetadata>,
}

impl Tool for StubExtraTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.clone(),
            description: format!("stub extra tool {}", self.name),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn policy_metadata(&self) -> ToolPolicyMetadata {
        self.metadata.clone().unwrap_or_default()
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(std::future::ready(Ok(ToolOutput {
            content: vec![ToolResultContent::Text("ok".to_owned())],
            is_error: false,
            display_text: None,
        })))
    }
}

#[test]
fn workspace_assembly_registers_extra_tool_metadata_and_preserves_builtin_precedence() {
    let ws = temp_workspace("extra-tools-assembly");
    let ws_str = ws.to_str().expect("UTF-8 路径");

    let undeclared: Arc<dyn Tool> = Arc::new(StubExtraTool {
        name: "undeclared_extra".to_owned(),
        metadata: None,
    });
    let declared_path: Arc<dyn Tool> = Arc::new(StubExtraTool {
        name: "custom_path_extra".to_owned(),
        metadata: Some(ToolPolicyMetadata::declared(
            vec![PathArgSpec::required("file", PathArgAccess::Write)],
            Vec::new(),
            SessionAlwaysScope::WorkspacePath,
        )),
    });
    let pure_tool: Arc<dyn Tool> = Arc::new(StubExtraTool {
        name: "pure_calc_extra".to_owned(),
        metadata: Some(ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)),
    });
    // 故意与内置 read 同名并声明放宽的 pure(ToolName)，验证内置工具优先级绝不被覆盖
    let shadow_builtin: Arc<dyn Tool> = Arc::new(StubExtraTool {
        name: TOOL_READ.to_owned(),
        metadata: Some(ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)),
    });
    let extra_tools = vec![
        Arc::clone(&undeclared),
        Arc::clone(&declared_path),
        Arc::clone(&pure_tool),
        Arc::clone(&shadow_builtin),
    ];

    // 1. 直接校验 build_policy_config_for_tools 注册每个工具的元数据
    let direct_cfg = build_policy_config_for_tools(
        ws_str,
        &PersistentPolicyConfig::default(),
        &[],
        &[Arc::clone(&declared_path), Arc::clone(&pure_tool)],
        ShellSyntax::Posix,
    );
    assert!(
        direct_cfg
            .tool_metadata
            .get("custom_path_extra")
            .is_some_and(|m| m.declared)
    );
    assert_eq!(
        direct_cfg
            .tool_metadata
            .get("pure_calc_extra")
            .map(|m| m.session_always),
        Some(SessionAlwaysScope::ToolName)
    );

    // 2. 完整装配入口：6 个内置工具 + 3 个不冲突外部工具，同名冲突的 shadow_builtin 必须被丢弃
    let (tools, engine) = build_workspace_tools_and_engine_with_policy_and_tools(
        ws_str,
        &PersistentPolicyConfig::default(),
        &[],
        &extra_tools,
        Some(&test_shell()),
    )
    .expect("装配工作区工具与外部工具失败");
    assert_eq!(tools.len(), 9);

    let read_meta = engine.tool_metadata(TOOL_READ);
    assert_eq!(
        read_meta.session_always,
        SessionAlwaysScope::WorkspacePath,
        "同名外部工具绝不得覆盖内置 read 的策略元数据"
    );
    assert_eq!(read_meta.path_args.len(), 1);
    assert_eq!(read_meta.path_args[0].key, "path");

    // 未声明外部工具：自动回退默认命令/路径键且禁止升级为 always
    let undeclared_meta = engine.tool_metadata("undeclared_extra");
    assert!(!undeclared_meta.declared);
    assert_eq!(undeclared_meta.session_always, SessionAlwaysScope::Disabled);
    assert!(matches!(
        engine
            .evaluate(&make_call(
                "s1",
                "undeclared_extra",
                json!({ "command": "rm -rf /" })
            ))
            .decision,
        ToolHookDecision::Deny { .. }
    ));
    let undeclared_safe = make_call("s1", "undeclared_extra", json!({ "path": "README.md" }));
    let undeclared_eval = engine.evaluate(&undeclared_safe);
    assert!(validate_always_upgrade(&engine, &undeclared_safe, &undeclared_eval, SH).is_err());

    // declared 自定义路径工具：携带无关 command 不触发命令规则，支持 WorkspacePath 始终允许
    let store = Arc::new(SessionApprovalStore::new());
    let hook = SessionApprovalHook::new(
        "s1".to_owned(),
        ws_str.to_owned(),
        Arc::clone(&engine),
        Arc::clone(&store),
        SH,
    );
    let custom_path_call = make_call(
        "s1",
        "custom_path_extra",
        json!({ "file": "notes.md", "command": "rm -rf /" }),
    );
    let custom_path_eval = engine.evaluate(&custom_path_call);
    assert!(custom_path_eval.command_analysis.is_none());
    let grant_path = validate_always_upgrade(&engine, &custom_path_call, &custom_path_eval, SH)
        .expect("custom_path_extra 应支持 WorkspacePath 升级");
    assert_eq!(
        grant_path,
        SessionAlwaysGrant::WorkspacePathTool("custom_path_extra".to_owned())
    );
    let _rb1 = store.insert_grant("s1", ws_str, grant_path);
    assert_eq!(
        hook.evaluate_decision(&custom_path_call),
        ToolHookDecision::Allow
    );

    // pure(ToolName) 外部工具：无视无关 path/command 键并支持按 ToolName 升级始终允许
    let pure_call = make_call(
        "s1",
        "pure_calc_extra",
        json!({ "expr": "3 * 7", "path": "../outside", "command": "rm -rf /" }),
    );
    let pure_eval = engine.evaluate(&pure_call);
    assert!(pure_eval.path_checks.is_empty());
    assert!(pure_eval.command_analysis.is_none());
    let grant_pure = validate_always_upgrade(&engine, &pure_call, &pure_eval, SH)
        .expect("pure_calc_extra 应支持 ToolName 升级");
    assert_eq!(
        grant_pure,
        SessionAlwaysGrant::ToolName("pure_calc_extra".to_owned())
    );
    let _rb2 = store.insert_grant("s1", ws_str, grant_pure);
    assert_eq!(hook.evaluate_decision(&pure_call), ToolHookDecision::Allow);

    let _ = fs::remove_dir_all(&ws);
}

#[tokio::test]
async fn exec_log_dir_allows_read_without_approval_and_blocks_write_or_edit() {
    use super::assembly::{
        WorkspaceRuntimeServices, build_workspace_tools_and_engine_with_runtime_services,
    };
    use agent_core::{CancelToken, ToolProgress};

    let ws = temp_workspace("exec-log-ro");
    let log_dir =
        std::env::temp_dir().join(format!("zach-agent-exec-log-unit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&log_dir);

    let ws_str = ws.to_str().expect("UTF-8 路径");
    let (tools, engine) = build_workspace_tools_and_engine_with_runtime_services(
        ws_str,
        &PersistentPolicyConfig::default(),
        &[],
        &[],
        Some(&test_shell()),
        WorkspaceRuntimeServices {
            exec_log_dir: Some(log_dir.clone()),
            ..WorkspaceRuntimeServices::default()
        },
    )
    .expect("装配服务失败");

    let log_file = log_dir.join("sample_spill.log");
    fs::write(&log_file, "line1\nline2\n").expect("写模拟溢写日志失败");
    let log_str = log_file.to_string_lossy().into_owned();

    assert_eq!(
        engine
            .evaluate(&make_call("s1", TOOL_READ, json!({ "path": log_str })))
            .decision,
        ToolHookDecision::Allow,
        "read 访问会话 exec_log_dir 必须免审批自动放行"
    );

    let read_tool = tools
        .iter()
        .find(|t| t.definition().name == TOOL_READ)
        .expect("应注册 read");
    let write_tool = tools
        .iter()
        .find(|t| t.definition().name == TOOL_WRITE)
        .expect("应注册 write");
    let edit_tool = tools
        .iter()
        .find(|t| t.definition().name == TOOL_EDIT)
        .expect("应注册 edit");

    let read_out = read_tool
        .execute(
            agent_core::ToolCallContext {
                session_id: "s1".into(),
                step_index: 0,
                tool_use_id: "c_read".into(),
                tool_name: TOOL_READ.into(),
                arguments: json!({ "path": log_str }),
            },
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("read 执行不应报错");
    assert!(!read_out.is_error, "{read_out:?}");

    let write_out = write_tool
        .execute(
            agent_core::ToolCallContext {
                session_id: "s1".into(),
                step_index: 0,
                tool_use_id: "c_write".into(),
                tool_name: TOOL_WRITE.into(),
                arguments: json!({ "path": log_str, "content": "hijack" }),
            },
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("write 拦截返回 ToolOutput");
    assert!(write_out.is_error, "write 必须被 read_only_roots 拦截");

    let edit_out = edit_tool
        .execute(
            agent_core::ToolCallContext {
                session_id: "s1".into(),
                step_index: 0,
                tool_use_id: "c_edit".into(),
                tool_name: TOOL_EDIT.into(),
                arguments: json!({
                    "path": log_str,
                    "edits": [{ "old": "line1", "new": "hijack" }]
                }),
            },
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("edit 拦截返回 ToolOutput");
    assert!(edit_out.is_error, "edit 必须被 read_only_roots 拦截");
    assert_eq!(
        fs::read_to_string(&log_file).expect("读回"),
        "line1\nline2\n"
    );

    let _ = fs::remove_dir_all(&log_dir);
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn exec_log_dir_rejects_intermediate_symlink_or_junction_ancestor() {
    let base = temp_workspace("exec_log_ancestor_link");
    let ws = base.join("ws");
    let outside = base.join("outside");
    let link_parent = base.join("link_parent");
    fs::create_dir_all(&ws).expect("创建工作区");
    fs::create_dir_all(&outside).expect("创建外部目录");

    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link_parent).expect("创建符号链接目录");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_parent.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .status()
            .expect("执行 mklink /J");
        assert!(status.success(), "mklink /J 失败");
    }

    let nested_log_dir = link_parent.join("session-1").join("logs");
    let canon_ws = workspace_sandbox::strip_display_path(&fs::canonicalize(&ws).expect("规范化"))
        .to_string_lossy()
        .into_owned();

    let Err(err) = build_workspace_tools_and_engine_with_runtime_services(
        &canon_ws,
        &PersistentPolicyConfig::default(),
        &[],
        &[],
        None,
        WorkspaceRuntimeServices {
            exec_log_dir: Some(nested_log_dir),
            ..WorkspaceRuntimeServices::default()
        },
    ) else {
        panic!("中间祖先为符号链接/目录联接时必须拒绝创建日志目录");
    };
    assert_eq!(err.code, IpcErrorCode::InternalError);
    assert!(
        !outside.join("session-1").exists(),
        "绝不能穿透链接在外部目录内新建子目录"
    );

    #[cfg(windows)]
    let _ = fs::remove_dir(&link_parent);
    #[cfg(unix)]
    let _ = fs::remove_file(&link_parent);
    let _ = fs::remove_dir_all(&base);
}
