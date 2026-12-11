use std::collections::HashMap;

use crate::common::rust_lexer::rust_files;

use super::support::{
    FORBIDDEN_AGENT_RUNTIME_DEPS, FORBIDDEN_APPROVAL_POLICY_DEPS, FORBIDDEN_BASE_CRATE_DEPS,
    FORBIDDEN_CONTEXT_MANAGER_DEPS, FORBIDDEN_PROVIDER_COMMON_DEPS, FORBIDDEN_TERMINAL_PTY_DEPS,
    closure_hits, find_ident_refs, load_workspace_prod_manifests, missing_provider_common_dep,
    parse_prod_deps, workspace_root,
};

#[test]
fn prod_dep_parser_and_closure_detectors_catch_base_and_tool_violations_and_ignore_dev() {
    let mut manifests = HashMap::new();
    for (label, manifest) in [
        (
            "normal",
            "[package]\nname = \"security-redact\"\n[dependencies]\nstorage-sqlite = { path = \"../storage-sqlite\" }\n",
        ),
        (
            "target",
            "[package]\nname = \"security-redact\"\n[target.'cfg(windows)'.dependencies]\ntokio = \"1\"\n",
        ),
        (
            "renamed package",
            "[package]\nname = \"security-redact\"\n[dependencies]\ndb = { package = \"storage-sqlite\", path = \"../storage-sqlite\" }\n",
        ),
        (
            "underscore alias",
            "[package]\nname = \"security-redact\"\n[dependencies]\nstorage_sqlite = { path = \"../storage-sqlite\" }\n",
        ),
    ] {
        manifests.insert("security-redact".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(&manifests, "security-redact", FORBIDDEN_BASE_CRATE_DEPS).is_empty(),
            "{label} 违规依赖必须被拦截"
        );
    }

    // 传递依赖拦截
    manifests.insert("tool-terminal".to_owned(), vec!["helper".to_owned()]);
    manifests.insert("helper".to_owned(), vec!["approval-policy".to_owned()]);
    assert_eq!(
        closure_hits(&manifests, "tool-terminal", &["approval-policy"]),
        vec!["tool-terminal -> helper -> approval-policy".to_owned()]
    );

    // 仅 [dev-dependencies] 放行
    manifests.insert(
        "tool-fs".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"tool-fs\"\n[dependencies]\nworkspace-sandbox = { path = \"../workspace-sandbox\" }\n[dev-dependencies]\napproval-policy = { path = \"../approval-policy\" }\n",
        ),
    );
    assert!(closure_hits(&manifests, "tool-fs", &["approval-policy"]).is_empty());

    // provider-common 缺失与重命名引入
    manifests.insert(
        "provider-demo".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"provider-demo\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n[dev-dependencies]\nprovider-common = { path = \"../provider-common\" }\n",
        ),
    );
    assert_eq!(
        missing_provider_common_dep(&manifests),
        vec!["provider-demo".to_owned()]
    );
    manifests.insert(
        "provider-demo".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"provider-demo\"\n[dependencies]\ncommon = { package = \"provider_common\", path = \"../provider-common\" }\n",
        ),
    );
    assert!(missing_provider_common_dep(&manifests).is_empty());

    // security-redact 引入 agent-core（G-01 / T-075 A2）
    manifests.insert(
        "security-redact".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"security-redact\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n",
        ),
    );
    assert_eq!(
        closure_hits(&manifests, "security-redact", FORBIDDEN_BASE_CRATE_DEPS),
        vec!["security-redact -> agent-core".to_owned()]
    );
    manifests.insert(
        "security-redact".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"security-redact\"\n[dependencies]\nregex = \"1\"\n[dev-dependencies]\nagent-core = { path = \"../agent-core\" }\n",
        ),
    );
    assert!(closure_hits(&manifests, "security-redact", FORBIDDEN_BASE_CRATE_DEPS).is_empty());
}

#[test]
fn prod_dep_closure_detectors_catch_runtime_approval_and_provider_common_reverse_deps() {
    let mut manifests = HashMap::new();

    // agent-runtime 反向引入桌面壳、系统钥匙串或 SQLite（T-075 A2）
    for (label, manifest) in [
        (
            "tauri",
            "[package]\nname = \"agent-runtime\"\n[dependencies]\ntauri = \"2\"\n",
        ),
        (
            "keyring target",
            "[package]\nname = \"agent-runtime\"\n[target.'cfg(windows)'.dependencies]\nkeyring = \"3\"\n",
        ),
        (
            "storage-sqlite renamed",
            "[package]\nname = \"agent-runtime\"\n[dependencies]\ndb = { package = \"storage_sqlite\", path = \"../storage-sqlite\" }\n",
        ),
    ] {
        manifests.insert("agent-runtime".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(&manifests, "agent-runtime", FORBIDDEN_AGENT_RUNTIME_DEPS).is_empty(),
            "agent-runtime 违规依赖 `{label}` 必须被拦截"
        );
    }
    manifests.insert("agent-runtime".to_owned(), vec!["mid-helper".to_owned()]);
    manifests.insert("mid-helper".to_owned(), vec!["storage-sqlite".to_owned()]);
    assert_eq!(
        closure_hits(&manifests, "agent-runtime", FORBIDDEN_AGENT_RUNTIME_DEPS),
        vec!["agent-runtime -> mid-helper -> storage-sqlite".to_owned()]
    );
    manifests.insert(
        "agent-runtime".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"agent-runtime\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n[dev-dependencies]\ntauri = \"2\"\nkeyring = \"3\"\nstorage-sqlite = { path = \"../storage-sqlite\" }\n",
        ),
    );
    assert!(closure_hits(&manifests, "agent-runtime", FORBIDDEN_AGENT_RUNTIME_DEPS).is_empty());

    // approval-policy 反向引入 tool-fs / tool-terminal（T-075 A2）
    for (label, manifest) in [
        (
            "tool-fs",
            "[package]\nname = \"approval-policy\"\n[dependencies]\ntool-fs = { path = \"../tool-fs\" }\n",
        ),
        (
            "tool-terminal renamed",
            "[package]\nname = \"approval-policy\"\n[dependencies]\nterm = { package = \"tool_terminal\", path = \"../tool-terminal\" }\n",
        ),
    ] {
        manifests.insert("approval-policy".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(
                &manifests,
                "approval-policy",
                FORBIDDEN_APPROVAL_POLICY_DEPS
            )
            .is_empty(),
            "approval-policy 违规依赖 `{label}` 必须被拦截"
        );
    }
    manifests.insert(
        "approval-policy".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"approval-policy\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n[dev-dependencies]\ntool-fs = { path = \"../tool-fs\" }\ntool-terminal = { path = \"../tool-terminal\" }\n",
        ),
    );
    assert!(
        closure_hits(
            &manifests,
            "approval-policy",
            FORBIDDEN_APPROVAL_POLICY_DEPS
        )
        .is_empty()
    );

    // provider-common 反向引入上层 crate / DB / keyring
    for manifest in [
        "[package]\nname = \"provider-common\"\n[dependencies]\nprovider-anthropic = { path = \"../provider-anthropic\" }\n",
        "[package]\nname = \"provider-common\"\n[target.'cfg(unix)'.dependencies]\nstorage-sqlite = { path = \"../storage-sqlite\" }\n",
        "[package]\nname = \"provider-common\"\n[dependencies]\nvault = { package = \"keyring\", version = \"3\" }\n",
    ] {
        manifests.insert("provider-common".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(
                &manifests,
                "provider-common",
                FORBIDDEN_PROVIDER_COMMON_DEPS
            )
            .is_empty()
        );
    }
}

#[test]
fn prod_dep_closure_detector_catches_terminal_pty_violations_and_ignores_dev() {
    let mut manifests = HashMap::new();
    // terminal-pty 反向引入审批、工具、桌面壳、运行时、网络或 DB（ADR-0026 / T-088 A1）
    for (label, manifest) in [
        (
            "approval-policy",
            "[package]\nname = \"terminal-pty\"\n[dependencies]\napproval-policy = { path = \"../approval-policy\" }\n",
        ),
        (
            "tool-terminal",
            "[package]\nname = \"terminal-pty\"\n[dependencies]\ntool-terminal = { path = \"../tool-terminal\" }\n",
        ),
        (
            "tauri-plugin",
            "[package]\nname = \"terminal-pty\"\n[dependencies]\ntauri-plugin-opener = \"2\"\n",
        ),
        (
            "storage-sqlite target",
            "[package]\nname = \"terminal-pty\"\n[target.'cfg(windows)'.dependencies]\ndb = { package = \"storage_sqlite\", path = \"../storage-sqlite\" }\n",
        ),
        (
            "agent-runtime",
            "[package]\nname = \"terminal-pty\"\n[dependencies]\nagent-runtime = { path = \"../agent-runtime\" }\n",
        ),
        (
            "reqwest",
            "[package]\nname = \"terminal-pty\"\n[dependencies]\nreqwest = \"0.12\"\n",
        ),
    ] {
        manifests.insert("terminal-pty".to_owned(), parse_prod_deps(manifest));
        assert!(
            !closure_hits(&manifests, "terminal-pty", FORBIDDEN_TERMINAL_PTY_DEPS).is_empty(),
            "terminal-pty 违规依赖 `{label}` 必须被拦截"
        );
    }
    manifests.insert(
        "terminal-pty".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"terminal-pty\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\nsecurity-redact = { path = \"../security-redact\" }\n[dev-dependencies]\ntool-terminal = { path = \"../tool-terminal\" }\ntauri = \"2\"\n",
        ),
    );
    assert!(closure_hits(&manifests, "terminal-pty", FORBIDDEN_TERMINAL_PTY_DEPS).is_empty());
}

fn assert_terminal_pty_closure_and_safety_guards(
    root: &std::path::Path,
    manifests: &HashMap<String, Vec<String>>,
) {
    let terminal_pty_hits = closure_hits(manifests, "terminal-pty", FORBIDDEN_TERMINAL_PTY_DEPS);
    assert!(
        terminal_pty_hits.is_empty(),
        "terminal-pty 生产依赖闭包不得包含审批、工具、桌面壳、运行时、网络或 DB：{terminal_pty_hits:#?}"
    );
    let terminal_pty_manifest =
        std::fs::read_to_string(root.join("crates/terminal-pty/Cargo.toml"))
            .expect("读取 crates/terminal-pty/Cargo.toml 失败");
    let terminal_pty_parsed: toml::Value =
        toml::from_str(&terminal_pty_manifest).expect("解析 crates/terminal-pty/Cargo.toml 失败");
    assert_eq!(
        terminal_pty_parsed
            .get("lints")
            .and_then(|v| v.get("workspace"))
            .and_then(toml::Value::as_bool),
        Some(true),
        "crates/terminal-pty/Cargo.toml 必须显式配置 [lints] workspace = true"
    );
    let terminal_pty_lib = std::fs::read_to_string(root.join("crates/terminal-pty/src/lib.rs"))
        .expect("读取 crates/terminal-pty/src/lib.rs 失败");
    assert_eq!(
        terminal_pty_lib.lines().next().unwrap_or_default().trim(),
        "#![forbid(unsafe_code)]",
        "crates/terminal-pty/src/lib.rs 顶行必须声明 #![forbid(unsafe_code)]"
    );
}

#[test]
fn workspace_base_and_tool_crate_prod_closures_are_clean() {
    let root = workspace_root();
    let manifests = load_workspace_prod_manifests(&root);
    for required in [
        "agent-runtime",
        "approval-policy",
        "command-guard",
        "context-manager",
        "provider-common",
        "security-redact",
        "terminal-pty",
        "tool-fs",
        "tool-terminal",
        "workspace-sandbox",
        "zach-agent",
    ] {
        assert!(
            manifests.contains_key(required),
            "工作区清单必须包含 {required}"
        );
    }

    // G-01: 基础 crate 生产依赖闭包不得反向引入上层、运行时或 IO/DB 库
    for base in ["security-redact", "workspace-sandbox", "command-guard"] {
        let hits = closure_hits(&manifests, base, FORBIDDEN_BASE_CRATE_DEPS);
        assert!(
            hits.is_empty(),
            "{base} 生产依赖不得包含上层、运行时或 IO/DB 库：{hits:#?}"
        );
    }
    assert!(
        manifests["command-guard"].is_empty(),
        "command-guard 应保持零生产依赖，实际：{:?}",
        manifests["command-guard"]
    );

    let agent_runtime_hits =
        closure_hits(&manifests, "agent-runtime", FORBIDDEN_AGENT_RUNTIME_DEPS);
    assert!(
        agent_runtime_hits.is_empty(),
        "agent-runtime 生产依赖闭包不得包含桌面壳、系统钥匙串或 SQLite：{agent_runtime_hits:#?}"
    );
    let approval_policy_hits = closure_hits(
        &manifests,
        "approval-policy",
        FORBIDDEN_APPROVAL_POLICY_DEPS,
    );
    assert!(
        approval_policy_hits.is_empty(),
        "approval-policy 生产依赖闭包不得包含 tool-fs/tool-terminal、上层运行时或桌面壳：{approval_policy_hits:#?}"
    );

    let provider_common_hits = closure_hits(
        &manifests,
        "provider-common",
        FORBIDDEN_PROVIDER_COMMON_DEPS,
    );
    assert!(
        provider_common_hits.is_empty(),
        "provider-common 生产依赖不得引入上层协议/存储/审批/桌面壳：{provider_common_hits:#?}"
    );
    assert!(
        manifests["agent-runtime"]
            .iter()
            .any(|d| d == "provider-common"),
        "crates/agent-runtime/Cargo.toml 生产依赖必须包含 provider-common（用于复用 MAX_MODEL_ID_CHARS 与 normalize_model_id）"
    );

    let context_manager_hits = closure_hits(
        &manifests,
        "context-manager",
        FORBIDDEN_CONTEXT_MANAGER_DEPS,
    );
    assert!(
        context_manager_hits.is_empty(),
        "context-manager 生产依赖闭包不得引入上层运行时、异步运行时、网络/DB 或桌面壳：{context_manager_hits:#?}"
    );

    // ADR-0026 / T-088 A1: terminal-pty 独立禁依闭包、[lints] workspace = true 与 #![forbid(unsafe_code)]
    assert_terminal_pty_closure_and_safety_guards(&root, &manifests);

    let mut turn_runner_files = Vec::new();
    let turn_runner_path = root.join("crates/agent-runtime/src/runtime/turn_runner.rs");
    if turn_runner_path.is_file() {
        turn_runner_files.push(turn_runner_path);
    }
    let turn_runner_dir = root.join("crates/agent-runtime/src/runtime/turn_runner");
    if turn_runner_dir.is_dir() {
        turn_runner_files.extend(rust_files(&turn_runner_dir));
    }
    assert!(
        !turn_runner_files.is_empty(),
        "未找到 turn_runner 源码文件（turn_runner.rs 或 turn_runner/）"
    );
    for file in turn_runner_files {
        let turn_runner_src = std::fs::read_to_string(&file).expect("读取 turn_runner 源码失败");
        for forbidden_ident in ["context_manager", "context_budget"] {
            let refs = find_ident_refs(&turn_runner_src, forbidden_ident);
            assert!(
                refs.is_empty(),
                "{} 严禁静态直接引用 {forbidden_ident}，须通过 agent-core 与 Context SPI 解耦，命中行：{refs:#?}",
                file.display()
            );
        }
    }

    // G-01: tool-fs 与 tool-terminal 生产依赖与源码均不得依赖 approval-policy
    for (pkg, src_rel) in [
        ("tool-fs", "crates/tool-fs/src"),
        ("tool-terminal", "crates/tool-terminal/src"),
    ] {
        let hits = closure_hits(&manifests, pkg, &["approval-policy"]);
        assert!(
            hits.is_empty(),
            "{pkg} 生产依赖闭包不得包含 approval-policy：{hits:#?}"
        );
        let files = rust_files(&root.join(src_rel));
        assert!(!files.is_empty(), "{src_rel} 源码文件列表不应为空");
        let mut refs = Vec::new();
        for file in files {
            let src = std::fs::read_to_string(&file).expect("读取源码失败");
            for line in find_ident_refs(&src, "approval_policy") {
                refs.push(format!("{}:{line}", file.display()));
            }
        }
        assert!(
            refs.is_empty(),
            "{src_rel} 生产代码不得引用 approval_policy：{refs:#?}"
        );
    }
}
