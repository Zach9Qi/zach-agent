use std::collections::HashMap;

use crate::common::rust_lexer::rust_files;

use super::support::{
    ALLOWED_RUNTIME_CONFIG_PROD_DEPS, ALLOWED_RUNTIME_DTO_OPTIONAL_DEPS,
    ALLOWED_RUNTIME_DTO_PROD_DEPS, FORBIDDEN_AGENT_RUNTIME_DEPS, FORBIDDEN_APPROVAL_POLICY_DEPS,
    FORBIDDEN_BASE_CRATE_DEPS, FORBIDDEN_CONTEXT_MANAGER_DEPS, FORBIDDEN_PROVIDER_COMMON_DEPS,
    FORBIDDEN_RUNTIME_CONFIG_DEPS, FORBIDDEN_RUNTIME_DTO_DEPS, FORBIDDEN_TERMINAL_PTY_DEPS,
    build_default_closure_graph, closure_hits, find_ident_refs, load_cargo_lock_deps,
    load_workspace_manifests, load_workspace_prod_deps_split, load_workspace_prod_manifests,
    missing_provider_common_dep, parse_manifest_deps, parse_manifest_deps_with_workspace,
    parse_prod_deps, parse_prod_deps_with_workspace, parse_workspace_deps, prod_dep_whitelist_diff,
    workspace_root,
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
        manifests.insert(
            "security-redact".to_owned(),
            parse_prod_deps(manifest).default_active,
        );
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
        )
        .default_active,
    );
    assert!(closure_hits(&manifests, "tool-fs", &["approval-policy"]).is_empty());

    // provider-common 缺失与重命名引入
    manifests.insert(
        "provider-demo".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"provider-demo\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n[dev-dependencies]\nprovider-common = { path = \"../provider-common\" }\n",
        )
        .default_active,
    );
    assert_eq!(
        missing_provider_common_dep(&manifests),
        vec!["provider-demo".to_owned()]
    );
    manifests.insert(
        "provider-demo".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"provider-demo\"\n[dependencies]\ncommon = { package = \"provider_common\", path = \"../provider-common\" }\n",
        )
        .default_active,
    );
    assert!(missing_provider_common_dep(&manifests).is_empty());

    // security-redact 引入 agent-core（G-01 / T-075 A2）
    manifests.insert(
        "security-redact".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"security-redact\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n",
        )
        .default_active,
    );
    assert_eq!(
        closure_hits(&manifests, "security-redact", FORBIDDEN_BASE_CRATE_DEPS),
        vec!["security-redact -> agent-core".to_owned()]
    );
    manifests.insert(
        "security-redact".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"security-redact\"\n[dependencies]\nregex = \"1\"\n[dev-dependencies]\nagent-core = { path = \"../agent-core\" }\n",
        )
        .default_active,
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
        manifests.insert(
            "agent-runtime".to_owned(),
            parse_prod_deps(manifest).default_active,
        );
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
        )
        .default_active,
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
        manifests.insert(
            "approval-policy".to_owned(),
            parse_prod_deps(manifest).default_active,
        );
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
        )
        .default_active,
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
        manifests.insert(
            "provider-common".to_owned(),
            parse_prod_deps(manifest).default_active,
        );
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
        manifests.insert(
            "terminal-pty".to_owned(),
            parse_prod_deps(manifest).default_active,
        );
        assert!(
            !closure_hits(&manifests, "terminal-pty", FORBIDDEN_TERMINAL_PTY_DEPS).is_empty(),
            "terminal-pty 违规依赖 `{label}` 必须被拦截"
        );
    }
    manifests.insert(
        "terminal-pty".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"terminal-pty\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\nsecurity-redact = { path = \"../security-redact\" }\n[dev-dependencies]\ntool-terminal = { path = \"../tool-terminal\" }\ntauri = \"2\"\n",
        )
        .default_active,
    );
    assert!(closure_hits(&manifests, "terminal-pty", FORBIDDEN_TERMINAL_PTY_DEPS).is_empty());
}

#[test]
fn prod_dep_closure_detectors_catch_runtime_dto_and_runtime_config_violations_and_ignore_dev() {
    let mut manifests = HashMap::new();
    for (label, manifest) in [
        (
            "command-guard",
            "[package]\nname = \"runtime-dto\"\n[dependencies]\ncommand-guard = { path = \"../command-guard\" }\n",
        ),
        (
            "terminal-pty",
            "[package]\nname = \"runtime-dto\"\n[dependencies]\nterminal-pty = { path = \"../terminal-pty\" }\n",
        ),
        (
            "provider-anthropic",
            "[package]\nname = \"runtime-dto\"\n[dependencies]\nprovider-anthropic = { path = \"../provider-anthropic\" }\n",
        ),
        (
            "tokio target",
            "[package]\nname = \"runtime-dto\"\n[target.'cfg(windows)'.dependencies]\ntokio = \"1\"\n",
        ),
        (
            "runtime-config reverse",
            "[package]\nname = \"runtime-dto\"\n[dependencies]\nruntime-config = { path = \"../runtime-config\" }\n",
        ),
        (
            "url",
            "[package]\nname = \"runtime-dto\"\n[dependencies]\nurl = \"2\"\n",
        ),
        (
            "ts-rs",
            "[package]\nname = \"runtime-dto\"\n[dependencies]\nts-rs = \"12\"\n",
        ),
        (
            "ts-rs activated by default feature",
            "[package]\nname = \"runtime-dto\"\n[features]\ndefault = [\"ts-export\"]\nts-export = [\"dep:ts-rs\"]\n[dependencies]\nts-rs = { version = \"12\", optional = true }\n",
        ),
    ] {
        manifests.insert(
            "runtime-dto".to_owned(),
            parse_prod_deps(manifest).default_active,
        );
        assert!(
            !closure_hits(&manifests, "runtime-dto", &FORBIDDEN_RUNTIME_DTO_DEPS).is_empty(),
            "runtime-dto 违规依赖 `{label}` 必须被拦截"
        );
    }
    manifests.insert(
        "runtime-dto".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"runtime-dto\"\n[features]\nts-export = [\"dep:ts-rs\"]\n[dependencies]\nagent-core = { path = \"../agent-core\" }\nsecurity-redact = { path = \"../security-redact\" }\nserde = \"1\"\nserde_json = \"1\"\nts-rs = { version = \"12\", optional = true }\n[dev-dependencies]\ntokio = \"1\"\nurl = \"2\"\n",
        )
        .default_active,
    );
    assert!(closure_hits(&manifests, "runtime-dto", &FORBIDDEN_RUNTIME_DTO_DEPS).is_empty());

    for (label, manifest) in [
        (
            "provider-common",
            "[package]\nname = \"runtime-config\"\n[dependencies]\nprovider-common = { path = \"../provider-common\" }\n",
        ),
        (
            "provider-openai-chat",
            "[package]\nname = \"runtime-config\"\n[dependencies]\nprovider-openai-chat = { path = \"../provider-openai-chat\" }\n",
        ),
        (
            "reqwest",
            "[package]\nname = \"runtime-config\"\n[dependencies]\nreqwest = \"0.13\"\n",
        ),
        (
            "approval-policy",
            "[package]\nname = \"runtime-config\"\n[dependencies]\napproval-policy = { path = \"../approval-policy\" }\n",
        ),
        (
            "storage-sqlite renamed",
            "[package]\nname = \"runtime-config\"\n[dependencies]\ndb = { package = \"storage_sqlite\", path = \"../storage-sqlite\" }\n",
        ),
    ] {
        manifests.insert(
            "runtime-config".to_owned(),
            parse_prod_deps(manifest).default_active,
        );
        assert!(
            !closure_hits(&manifests, "runtime-config", &FORBIDDEN_RUNTIME_CONFIG_DEPS).is_empty(),
            "runtime-config 违规依赖 `{label}` 必须被拦截"
        );
    }
    manifests.insert(
        "runtime-config".to_owned(),
        parse_prod_deps(
            "[package]\nname = \"runtime-config\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\nruntime-dto = { path = \"../runtime-dto\" }\nworkspace-sandbox = { path = \"../workspace-sandbox\" }\ncommand-guard = { path = \"../command-guard\" }\nurl = \"2\"\nserde = \"1\"\nserde_json = \"1\"\n[dev-dependencies]\nprovider-anthropic = { path = \"../provider-anthropic\" }\n",
        )
        .default_active,
    );
    assert!(closure_hits(&manifests, "runtime-config", &FORBIDDEN_RUNTIME_CONFIG_DEPS).is_empty());
}

#[test]
fn parse_prod_deps_distinguishes_default_active_vs_optional_and_propagates_workspace_features() {
    // 正向：非默认 feature 下的 optional = true 归入 optional_inactive，弱依赖 dep?/feat 亦不激活
    let inactive = parse_prod_deps(
        "[package]\nname = \"runtime-dto\"\n[features]\ndefault = [\"ts-rs?/serde-compat\"]\nts-export = [\"dep:ts-rs\"]\n[dependencies]\nserde = \"1\"\nts-rs = { version = \"12\", optional = true }\n",
    );
    assert_eq!(inactive.default_active, vec!["serde".to_owned()]);
    assert_eq!(inactive.optional_inactive, vec!["ts-rs".to_owned()]);

    // 负向：任一方式在 [features].default 中激活 optional 依赖（传递、dep:、隐式同名、非弱 dep/feat、改名）均计入 default_active
    for (label, manifest) in [
        (
            "transitive default feature",
            "[package]\nname = \"demo\"\n[features]\ndefault = [\"a\"]\na = [\"b\"]\nb = [\"dep:ts-rs\"]\n[dependencies]\nts-rs = { version = \"12\", optional = true }\n",
        ),
        (
            "implicit optional feature",
            "[package]\nname = \"demo\"\n[features]\ndefault = [\"ts-rs\"]\n[dependencies]\nts-rs = { version = \"12\", optional = true }\n",
        ),
        (
            "non-weak dep/feat",
            "[package]\nname = \"demo\"\n[features]\ndefault = [\"ts-rs/serde-compat\"]\n[dependencies]\nts-rs = { version = \"12\", optional = true }\n",
        ),
        (
            "renamed optional package",
            "[package]\nname = \"demo\"\n[features]\ndefault = [\"dep:my_ts\"]\n[dependencies]\nmy_ts = { package = \"ts-rs\", version = \"12\", optional = true }\n",
        ),
    ] {
        let parsed = parse_prod_deps(manifest);
        assert_eq!(
            parsed.default_active,
            vec!["ts-rs".to_owned()],
            "{label} 必须将 ts-rs 计入 default_active"
        );
        assert!(parsed.optional_inactive.is_empty());
    }

    // 跨工作区 feature 传播：下游默认启用 runtime-dto/ts-export 时，zach-agent 默认闭包必须捕获 ts-rs
    let dto_manifest = parse_manifest_deps(
        "[package]\nname = \"runtime-dto\"\n[features]\nts-export = [\"dep:ts-rs\"]\n[dependencies]\nserde = \"1\"\nts-rs = { version = \"12\", optional = true }\n",
    );
    let clean_shell = parse_manifest_deps(
        "[package]\nname = \"zach-agent\"\n[dependencies]\nruntime-dto = { path = \"../crates/runtime-dto\" }\n",
    );
    let leaky_shell = parse_manifest_deps(
        "[package]\nname = \"zach-agent\"\n[dependencies]\nruntime-dto = { path = \"../crates/runtime-dto\", features = [\"ts-export\"] }\n",
    );
    let lock = HashMap::from([(
        "runtime-dto".to_owned(),
        vec!["serde".to_owned(), "ts-rs".to_owned()],
    )]);

    let clean_ws = HashMap::from([
        ("runtime-dto".to_owned(), dto_manifest.clone()),
        ("zach-agent".to_owned(), clean_shell),
    ]);
    let clean_graph = build_default_closure_graph(&clean_ws, &lock, "zach-agent");
    assert!(closure_hits(&clean_graph, "zach-agent", &["ts-rs"]).is_empty());

    let leaky_ws = HashMap::from([
        ("runtime-dto".to_owned(), dto_manifest),
        ("zach-agent".to_owned(), leaky_shell),
    ]);
    let leaky_graph = build_default_closure_graph(&leaky_ws, &lock, "zach-agent");
    assert_eq!(
        closure_hits(&leaky_graph, "zach-agent", &["ts-rs"]),
        vec!["zach-agent -> runtime-dto -> ts-rs".to_owned()]
    );
}

#[test]
fn workspace_dependency_inheritance_propagates_package_and_features() {
    let lock = HashMap::from([(
        "runtime-dto".to_owned(),
        vec!["serde".to_owned(), "ts-rs".to_owned()],
    )]);

    // 1. 正向：正常可选 ts-rs = { workspace = true, optional = true } 未激活时不误报
    let clean_ws_deps = parse_workspace_deps(
        "[workspace.dependencies]\nts-rs = { version = \"12.0.1\", features = [\"no-serde-warnings\"] }\nruntime-dto = { path = \"crates/runtime-dto\" }\n",
    );
    let dto_toml = "[package]\nname = \"runtime-dto\"\n[features]\nts-export = [\"dep:ts-rs\"]\n[dependencies]\nserde = \"1\"\nts-rs = { workspace = true, optional = true }\n";
    let dto_split = parse_prod_deps_with_workspace(dto_toml, Some(&clean_ws_deps));
    assert_eq!(dto_split.default_active, vec!["serde".to_owned()]);
    assert_eq!(dto_split.optional_inactive, vec!["ts-rs".to_owned()]);

    let clean_ws = HashMap::from([
        (
            "runtime-dto".to_owned(),
            parse_manifest_deps_with_workspace(dto_toml, Some(&clean_ws_deps)),
        ),
        (
            "zach-agent".to_owned(),
            parse_manifest_deps_with_workspace(
                "[package]\nname = \"zach-agent\"\n[dependencies]\nruntime-dto = { workspace = true }\n",
                Some(&clean_ws_deps),
            ),
        ),
    ]);
    for root in ["runtime-dto", "zach-agent"] {
        assert!(
            closure_hits(
                &build_default_closure_graph(&clean_ws, &lock, root),
                root,
                &["ts-rs"]
            )
            .is_empty()
        );
    }

    // 2. 负向：根 [workspace.dependencies] 为 runtime-dto 预设 features = ["ts-export"]，成员以 workspace = true 继承必被捕获
    let leaky_feat_ws_deps = parse_workspace_deps(
        "[workspace.dependencies]\nts-rs = { version = \"12.0.1\" }\nruntime-dto = { path = \"crates/runtime-dto\", features = [\"ts-export\"] }\n",
    );
    let leaky_feat_ws = HashMap::from([
        (
            "runtime-dto".to_owned(),
            parse_manifest_deps_with_workspace(dto_toml, Some(&leaky_feat_ws_deps)),
        ),
        (
            "zach-agent".to_owned(),
            parse_manifest_deps_with_workspace(
                "[package]\nname = \"zach-agent\"\n[dependencies]\nruntime-dto = { workspace = true, features = [\"extra\"] }\n",
                Some(&leaky_feat_ws_deps),
            ),
        ),
    ]);
    assert_eq!(
        closure_hits(
            &build_default_closure_graph(&leaky_feat_ws, &lock, "zach-agent"),
            "zach-agent",
            &["ts-rs"]
        ),
        vec!["zach-agent -> runtime-dto -> ts-rs".to_owned()]
    );

    // 3. 负向：根 [workspace.dependencies] 通过 package = "ts-rs" 改名，成员以 workspace = true 继承必被捕获
    let renamed_ws_deps = parse_workspace_deps(
        "[workspace.dependencies]\nmy_ts = { package = \"ts_rs\", version = \"12.0.1\" }\nruntime-dto = { path = \"crates/runtime-dto\" }\n",
    );
    let renamed_dto_toml = "[package]\nname = \"runtime-dto\"\n[dependencies]\nserde = \"1\"\nmy_ts = { workspace = true }\n";
    let renamed_split = parse_prod_deps_with_workspace(renamed_dto_toml, Some(&renamed_ws_deps));
    assert_eq!(
        renamed_split.default_active,
        vec!["serde".to_owned(), "ts-rs".to_owned()]
    );
    let renamed_ws = HashMap::from([
        (
            "runtime-dto".to_owned(),
            parse_manifest_deps_with_workspace(renamed_dto_toml, Some(&renamed_ws_deps)),
        ),
        (
            "zach-agent".to_owned(),
            parse_manifest_deps_with_workspace(
                "[package]\nname = \"zach-agent\"\n[dependencies]\nruntime-dto = { workspace = true }\n",
                Some(&renamed_ws_deps),
            ),
        ),
    ]);
    assert_eq!(
        closure_hits(
            &build_default_closure_graph(&renamed_ws, &lock, "runtime-dto"),
            "runtime-dto",
            &["ts-rs"]
        ),
        vec!["runtime-dto -> ts-rs".to_owned()]
    );
    assert_eq!(
        closure_hits(
            &build_default_closure_graph(&renamed_ws, &lock, "zach-agent"),
            "zach-agent",
            &["ts-rs"]
        ),
        vec!["zach-agent -> runtime-dto -> ts-rs".to_owned()]
    );
}

#[test]
fn workspace_dependency_inheritance_respects_cargo_default_features_semantics() {
    let lock = HashMap::from([(
        "runtime-dto".to_owned(),
        vec!["serde".to_owned(), "ts-rs".to_owned()],
    )]);
    let ws_deps = parse_workspace_deps(
        "[workspace.dependencies]\nts-rs = { version = \"12.0.1\" }\ndto_no_def = { package = \"runtime-dto\", path = \"crates/runtime-dto\", default-features = false }\ndto_with_def = { package = \"runtime-dto\", path = \"crates/runtime-dto\" }\n",
    );
    let dto_default_on = parse_manifest_deps_with_workspace(
        "[package]\nname = \"runtime-dto\"\n[features]\ndefault = [\"ts-export\"]\nts-export = [\"dep:ts-rs\"]\n[dependencies]\nts-rs = { workspace = true, optional = true }\n",
        Some(&ws_deps),
    );

    // 1. workspace=false 且成员未设 -> 保持 false；非 workspace 依赖成员设 false -> 正常关闭
    for shell_toml in [
        "[package]\nname = \"zach-agent\"\n[dependencies]\ndto_no_def = { workspace = true }\n",
        "[package]\nname = \"zach-agent\"\n[dependencies]\nruntime-dto = { path = \"../crates/runtime-dto\", default-features = false }\n",
    ] {
        let ws = HashMap::from([
            ("runtime-dto".to_owned(), dto_default_on.clone()),
            (
                "zach-agent".to_owned(),
                parse_manifest_deps_with_workspace(shell_toml, Some(&ws_deps)),
            ),
        ]);
        assert!(
            closure_hits(
                &build_default_closure_graph(&ws, &lock, "zach-agent"),
                "zach-agent",
                &["ts-rs"]
            )
            .is_empty()
        );
    }

    // 2. workspace=false 且成员显式 true -> 启用 default；workspace=true 时成员设 false 按 Cargo 语义无效（仍启用 default），不放行绕过
    for shell_toml in [
        "[package]\nname = \"zach-agent\"\n[dependencies]\ndto_no_def = { workspace = true, default-features = true }\n",
        "[package]\nname = \"zach-agent\"\n[dependencies]\ndto_with_def = { workspace = true, default-features = false }\n",
    ] {
        let ws = HashMap::from([
            ("runtime-dto".to_owned(), dto_default_on.clone()),
            (
                "zach-agent".to_owned(),
                parse_manifest_deps_with_workspace(shell_toml, Some(&ws_deps)),
            ),
        ]);
        assert_eq!(
            closure_hits(
                &build_default_closure_graph(&ws, &lock, "zach-agent"),
                "zach-agent",
                &["ts-rs"]
            ),
            vec!["zach-agent -> runtime-dto -> ts-rs".to_owned()]
        );
    }
}

#[test]
fn runtime_dto_and_config_whitelists_and_full_no_io_blacklist_catch_violations() {
    // 1. 严格生产依赖白名单正反自检（覆盖多余未授权依赖、缺失必需依赖与 dev/optional 放行）
    let valid_dto = parse_prod_deps(
        "[package]\nname = \"runtime-dto\"\n[features]\nts-export = [\"dep:ts-rs\"]\n[dependencies]\nagent-core = { path = \"../agent-core\" }\nsecurity-redact = { path = \"../security-redact\" }\nserde = \"1\"\nserde_json = \"1\"\nts-rs = { version = \"12\", optional = true }\n[dev-dependencies]\nanyhow = \"1\"\n",
    );
    assert_eq!(
        prod_dep_whitelist_diff(&valid_dto.default_active, ALLOWED_RUNTIME_DTO_PROD_DEPS),
        (Vec::new(), Vec::new())
    );
    assert_eq!(
        prod_dep_whitelist_diff(
            &valid_dto.optional_inactive,
            ALLOWED_RUNTIME_DTO_OPTIONAL_DEPS
        ),
        (Vec::new(), Vec::new())
    );
    let extra_dto = parse_prod_deps(
        "[package]\nname = \"runtime-dto\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\nsecurity-redact = { path = \"../security-redact\" }\nserde = \"1\"\nserde_json = \"1\"\n[target.'cfg(unix)'.dependencies]\nregex = \"1\"\n",
    );
    assert_eq!(
        prod_dep_whitelist_diff(&extra_dto.default_active, ALLOWED_RUNTIME_DTO_PROD_DEPS),
        (vec!["regex".to_owned()], Vec::new())
    );
    let missing_dto = parse_prod_deps(
        "[package]\nname = \"runtime-dto\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\nserde = \"1\"\nserde_json = \"1\"\n",
    );
    assert_eq!(
        prod_dep_whitelist_diff(&missing_dto.default_active, ALLOWED_RUNTIME_DTO_PROD_DEPS),
        (Vec::new(), vec!["security-redact".to_owned()])
    );

    let valid_config = parse_prod_deps(
        "[package]\nname = \"runtime-config\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\ncommand-guard = { path = \"../command-guard\" }\nruntime-dto = { path = \"../runtime-dto\" }\nserde = \"1\"\nserde_json = \"1\"\nurl = \"2\"\nworkspace-sandbox = { path = \"../workspace-sandbox\" }\n[dev-dependencies]\ntempfile = \"3\"\n",
    );
    assert_eq!(
        prod_dep_whitelist_diff(
            &valid_config.default_active,
            ALLOWED_RUNTIME_CONFIG_PROD_DEPS
        ),
        (Vec::new(), Vec::new())
    );
    let extra_config = parse_prod_deps(
        "[package]\nname = \"runtime-config\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\ncommand-guard = { path = \"../command-guard\" }\nruntime-dto = { path = \"../runtime-dto\" }\nserde = \"1\"\nserde_json = \"1\"\nurl = \"2\"\nworkspace-sandbox = { path = \"../workspace-sandbox\" }\nanyhow = \"1\"\n",
    );
    assert_eq!(
        prod_dep_whitelist_diff(
            &extra_config.default_active,
            ALLOWED_RUNTIME_CONFIG_PROD_DEPS
        ),
        (vec!["anyhow".to_owned()], Vec::new())
    );
    let missing_config = parse_prod_deps(
        "[package]\nname = \"runtime-config\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\nruntime-dto = { path = \"../runtime-dto\" }\nserde = \"1\"\nserde_json = \"1\"\nurl = \"2\"\nworkspace-sandbox = { path = \"../workspace-sandbox\" }\n",
    );
    assert_eq!(
        prod_dep_whitelist_diff(
            &missing_config.default_active,
            ALLOWED_RUNTIME_CONFIG_PROD_DEPS
        ),
        (Vec::new(), vec!["command-guard".to_owned()])
    );

    // 2. 全量网络/TLS/异步/DB 禁用集合在传递依赖闭包中全部拦截
    let no_io_crates = [
        "sqlx",
        "sqlx-sqlite",
        "diesel",
        "diesel-async",
        "sea-orm",
        "sled",
        "rocksdb",
        "ureq",
        "surf",
        "isahc",
        "awc",
        "h2",
        "rustls",
        "native-tls",
        "async-io",
        "mio",
    ];
    for dep in no_io_crates {
        let mut graph = HashMap::new();
        graph.insert("runtime-dto".to_owned(), vec!["mid-transitive".to_owned()]);
        graph.insert(
            "runtime-config".to_owned(),
            vec!["mid-transitive".to_owned()],
        );
        graph.insert("mid-transitive".to_owned(), vec![dep.to_owned()]);
        assert_eq!(
            closure_hits(&graph, "runtime-dto", &FORBIDDEN_RUNTIME_DTO_DEPS),
            vec![format!("runtime-dto -> mid-transitive -> {dep}")],
            "runtime-dto 传递闭包必须拦截 {dep}"
        );
        assert_eq!(
            closure_hits(&graph, "runtime-config", &FORBIDDEN_RUNTIME_CONFIG_DEPS),
            vec![format!("runtime-config -> mid-transitive -> {dep}")],
            "runtime-config 传递闭包必须拦截 {dep}"
        );
    }
}

fn assert_crate_workspace_lints_and_forbid_unsafe(root: &std::path::Path, crate_dir: &str) {
    let manifest_rel = format!("crates/{crate_dir}/Cargo.toml");
    let manifest_text = std::fs::read_to_string(root.join(&manifest_rel))
        .unwrap_or_else(|e| panic!("读取 {manifest_rel} 失败：{e}"));
    let parsed: toml::Value =
        toml::from_str(&manifest_text).unwrap_or_else(|e| panic!("解析 {manifest_rel} 失败：{e}"));
    assert_eq!(
        parsed
            .get("lints")
            .and_then(|v| v.get("workspace"))
            .and_then(toml::Value::as_bool),
        Some(true),
        "{manifest_rel} 必须显式配置 [lints] workspace = true"
    );
    let lib_rel = format!("crates/{crate_dir}/src/lib.rs");
    let lib_text = std::fs::read_to_string(root.join(&lib_rel))
        .unwrap_or_else(|e| panic!("读取 {lib_rel} 失败：{e}"));
    assert_eq!(
        lib_text.lines().next().unwrap_or_default().trim(),
        "#![forbid(unsafe_code)]",
        "{lib_rel} 顶行必须声明 #![forbid(unsafe_code)]"
    );
}

fn assert_runtime_dto_and_config_closures_and_safety_guards(
    root: &std::path::Path,
    manifests: &HashMap<String, Vec<String>>,
) {
    let lock_deps = load_cargo_lock_deps(root);
    let ws_manifests = load_workspace_manifests(root);
    let split_deps = load_workspace_prod_deps_split(root);
    for (pkg, allowed, allowed_optional, forbidden) in [
        (
            "runtime-dto",
            ALLOWED_RUNTIME_DTO_PROD_DEPS,
            ALLOWED_RUNTIME_DTO_OPTIONAL_DEPS,
            FORBIDDEN_RUNTIME_DTO_DEPS.as_slice(),
        ),
        (
            "runtime-config",
            ALLOWED_RUNTIME_CONFIG_PROD_DEPS,
            &[][..],
            FORBIDDEN_RUNTIME_CONFIG_DEPS.as_slice(),
        ),
    ] {
        assert_crate_workspace_lints_and_forbid_unsafe(root, pkg);
        let (unexpected, missing) = prod_dep_whitelist_diff(&manifests[pkg], allowed);
        assert!(
            unexpected.is_empty() && missing.is_empty(),
            "{pkg} 默认生产依赖必须严格等于白名单 {allowed:?}（多出={unexpected:?}，缺失={missing:?}）"
        );
        let (unexpected_opt, missing_opt) =
            prod_dep_whitelist_diff(&split_deps[pkg].optional_inactive, allowed_optional);
        assert!(
            unexpected_opt.is_empty() && missing_opt.is_empty(),
            "{pkg} 可选非默认依赖必须严格等于白名单 {allowed_optional:?}（多出={unexpected_opt:?}，缺失={missing_opt:?}）"
        );
        let manifest_hits = closure_hits(manifests, pkg, forbidden);
        assert!(
            manifest_hits.is_empty(),
            "{pkg} 生产依赖闭包不得引入异步/网络/TLS/协议/工具/策略/存储/桌面壳/默认 ts-rs：{manifest_hits:#?}"
        );
        assert!(lock_deps.contains_key(pkg), "Cargo.lock 必须包含 {pkg}");
        let default_graph = build_default_closure_graph(&ws_manifests, &lock_deps, pkg);
        let default_lock_hits = closure_hits(&default_graph, pkg, forbidden);
        assert!(
            default_lock_hits.is_empty(),
            "{pkg} 默认构建传递依赖闭包（含 Cargo.lock 外部依赖）不得引入禁用 crate：{default_lock_hits:#?}"
        );
    }

    // ADR-0029 第 3 节：锁定桌面端默认构建（zach-agent）及 runtime-config 默认依赖闭包均零 ts-rs 污染
    for pkg in [
        "runtime-dto",
        "runtime-config",
        "agent-runtime",
        "zach-agent",
    ] {
        let default_graph = build_default_closure_graph(&ws_manifests, &lock_deps, pkg);
        let ts_rs_hits = closure_hits(&default_graph, pkg, &["ts-rs"]);
        assert!(
            ts_rs_hits.is_empty(),
            "{pkg} 默认生产依赖闭包不得激活 ts-rs：{ts_rs_hits:#?}"
        );
    }

    // T-118 A1：锁定桌面端默认构建（zach-agent）零 e2e-harness / tauri-plugin-wdio-webdriver 激活
    let shell_default_graph = build_default_closure_graph(&ws_manifests, &lock_deps, "zach-agent");
    let wdio_hits = closure_hits(
        &shell_default_graph,
        "zach-agent",
        &["tauri-plugin-wdio-webdriver"],
    );
    assert!(
        wdio_hits.is_empty(),
        "zach-agent 默认生产依赖闭包不得激活 tauri-plugin-wdio-webdriver：{wdio_hits:#?}"
    );
    for opt_dep in ["tauri-plugin-wdio-webdriver", "reqwest", "serde-json"] {
        assert!(
            split_deps["zach-agent"]
                .optional_inactive
                .iter()
                .any(|d| d == opt_dep),
            "src-tauri/Cargo.toml 中的 {opt_dep} 必须保持默认未激活的 optional 依赖（仅由 e2e-harness feature 启用），实际 optional_inactive={:?}",
            split_deps["zach-agent"].optional_inactive
        );
    }

    assert!(
        manifests["agent-runtime"]
            .iter()
            .any(|d| d == "runtime-dto")
            && manifests["agent-runtime"]
                .iter()
                .any(|d| d == "runtime-config"),
        "crates/agent-runtime/Cargo.toml 生产依赖必须包含 runtime-dto 与 runtime-config"
    );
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
    assert_crate_workspace_lints_and_forbid_unsafe(root, "terminal-pty");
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
        "runtime-config",
        "runtime-dto",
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

    // ADR-0029 / T-112 A1: runtime-dto 与 runtime-config 严格纯同步无网络闭包与安全头守卫
    assert_runtime_dto_and_config_closures_and_safety_guards(&root, &manifests);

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
