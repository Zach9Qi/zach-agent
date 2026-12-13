use crate::common::rust_lexer::rust_files;

use super::support::{
    DUPLICATE_LEXER_FNS, FORBIDDEN_PATH_HELPER_FNS, FORBIDDEN_SCANNER_FNS,
    FORBIDDEN_SHARED_PROVIDER_FNS, collect_member_prod_entrypoints, find_boundary_sentinel_refs,
    find_const_def, find_duplicate_program_normalizer_refs, find_fn_defs_matching,
    find_hardcoded_builtin_tool_refs, find_ident_refs, find_let_underscore_must_use_allows,
    find_scattered_poison_recoveries, has_prod_let_underscore_must_use_deny,
    is_forbidden_command_lexer_fn, load_workspace_prod_manifests, missing_provider_common_dep,
    workspace_member_dirs, workspace_prod_target_entrypoints, workspace_root,
    workspace_src_dirs_except,
};

#[test]
fn source_scanners_catch_redefinitions_and_hardcoding_and_ignore_comments_and_cfg_test() {
    // G-07: security-redact 扫描器防复制
    let bad_scanners = "\
pub fn redact_sensitive_text(s: &str) -> String { s.into() }
let q = '\"'; fn redact_sk_tokens() {}
#[cfg(test)]
use std::fmt;
fn redact_prefixed_secret() {}
#[cfg(test)]
mod unit { fn is_secret_token_char() {} }
fn is_secret_token_char() {}
";
    assert_eq!(
        find_fn_defs_matching(bad_scanners, |n| FORBIDDEN_SCANNER_FNS.contains(&n)),
        vec![
            (1, "redact_sensitive_text".to_owned()),
            (2, "redact_sk_tokens".to_owned()),
            (5, "redact_prefixed_secret".to_owned()),
            (8, "is_secret_token_char".to_owned()),
        ]
    );
    assert!(
        find_fn_defs_matching(
            "// fn redact_sensitive_text\npub use security_redact::redact_text as redact_sensitive_text;\n#[cfg(test)]\nmod tests { fn redact_sk_tokens() {} }\n",
            |n| FORBIDDEN_SCANNER_FNS.contains(&n)
        )
        .is_empty()
    );

    // G-07: command-guard 与 workspace-sandbox 辅助函数防复制与标识符引用
    let bad_cmd = "\
let q = '\"'; pub fn has_unquoted_redirection_or_wildcard_for() {}
/* 块注释 */ fn has_unquoted_redirection_or_wildcard_custom() {}
#[cfg(test)]
use approval_policy::PolicyConfig;
pub(crate) fn extract_safe_command_prefix() {}
fn inspect_command_high_risk_baseline_copy() {}
";
    assert_eq!(
        find_fn_defs_matching(bad_cmd, is_forbidden_command_lexer_fn),
        vec![
            (1, "has_unquoted_redirection_or_wildcard_for".to_owned()),
            (2, "has_unquoted_redirection_or_wildcard_custom".to_owned()),
            (5, "extract_safe_command_prefix".to_owned()),
            (6, "inspect_command_high_risk_baseline_copy".to_owned()),
        ]
    );
    assert!(
        find_fn_defs_matching(
            "let note = r#\"fn has_unquoted_redirection_or_wildcard() {}\"#;\npub use command_guard::extract_safe_command_prefix;\n#[cfg(test)]\nmod t { fn has_unquoted_redirection_or_wildcard() {} }\n",
            is_forbidden_command_lexer_fn
        )
        .is_empty()
    );
    assert_eq!(
        find_fn_defs_matching(
            "let q = '\"'; fn strip_display_path() {}\n#[cfg(test)]\nuse std::fmt;\nfn is_windows_drive_absolute() {}\nfn snapshot_path_key() {}\nfn workspace_roots_equivalent() {}\n",
            |n| FORBIDDEN_PATH_HELPER_FNS.contains(&n)
        ),
        vec![
            (1, "strip_display_path".to_owned()),
            (4, "is_windows_drive_absolute".to_owned()),
            (5, "snapshot_path_key".to_owned()),
            (6, "workspace_roots_equivalent".to_owned()),
        ]
    );
    assert_eq!(
        find_ident_refs(
            "let q = '\"'; use approval_policy::PolicyError;\n#[cfg(test)]\nuse approval_policy::PolicyConfig;\n// approval_policy\n",
            "approval_policy"
        ),
        vec![1]
    );

    // G-11: approval-policy 内置工具名硬编码检测
    let bad_tools = "\
fn check(name: &str) -> bool {
    let q = '\"';
    matches!(name, \"read\" | \"write\" | \"edit\" | \"grep\" | \"find\" | \"exec\" | \"terminals\")
        || name == r#\"exec\"#
        || name == TOOL_READ
        || name == TOOL_EXEC
        || name == TOOL_TERMINALS
}
";
    assert_eq!(
        find_hardcoded_builtin_tool_refs(bad_tools),
        vec![
            (3, "\"read\"".to_owned()),
            (3, "\"write\"".to_owned()),
            (3, "\"edit\"".to_owned()),
            (3, "\"grep\"".to_owned()),
            (3, "\"find\"".to_owned()),
            (3, "\"exec\"".to_owned()),
            (3, "\"terminals\"".to_owned()),
            (4, "\"exec\"".to_owned()),
            (5, "TOOL_READ".to_owned()),
            (6, "TOOL_EXEC".to_owned()),
            (7, "TOOL_TERMINALS".to_owned()),
        ]
    );
    assert!(
        find_hardcoded_builtin_tool_refs(
            "// \"exec\" TOOL_WRITE\n/* \"read\" TOOL_EXEC */\npub fn inspect(key: &str) -> bool { matches!(key, \"path\" | \"command\" | \"cwd\") }\n#[cfg(test)]\nmod tests { const SAMPLE: &str = \"exec\"; }\n"
        )
        .is_empty()
    );
}

#[test]
fn provider_and_agent_core_primitive_scanners_catch_redefinitions() {
    // G-08: provider-common 公共函数与 agent-core 模型原语常量/函数唯一真相源
    let bad_provider = "\
let q = '\"'; fn is_retryable_status(status: u16) -> bool { status == 429 }
#[cfg(test)]
use std::time::Duration;
fn parse_retry_after() {}
#[cfg(test)]
mod unit { fn backoff_delay() {} }
fn redact_tokens(s: &str) -> String { s.into() }
fn encode_image_url() {}
fn deserialize_null_default() {}
fn is_retryable_error_code() {}
";
    assert_eq!(
        find_fn_defs_matching(bad_provider, |n| FORBIDDEN_SHARED_PROVIDER_FNS.contains(&n)),
        vec![
            (1, "is_retryable_status".to_owned()),
            (4, "parse_retry_after".to_owned()),
            (7, "redact_tokens".to_owned()),
            (8, "encode_image_url".to_owned()),
            (9, "deserialize_null_default".to_owned()),
            (10, "is_retryable_error_code".to_owned()),
        ]
    );
    assert_eq!(
        find_fn_defs_matching(
            "pub fn normalize_model_id(raw: &str) -> Option<String> { None }\n",
            |n| n == "normalize_model_id"
        ),
        vec![(1, "normalize_model_id".to_owned())]
    );
    assert_eq!(
        find_const_def(
            "pub const MAX_MODEL_ID_CHARS: usize = 128;\npub const DEFAULT_API_PATH_PREFIX: &str = \"/v1\";\n",
            "MAX_MODEL_ID_CHARS"
        ),
        vec![1]
    );
    assert_eq!(
        find_const_def(
            "pub const DEFAULT_API_PATH_PREFIX: &str = \"/v1\";\n",
            "DEFAULT_API_PATH_PREFIX"
        ),
        vec![1]
    );
    assert_eq!(
        find_const_def(
            "pub const MAX_IMAGE_FILE_BYTES: usize = 5 * 1024 * 1024;\npub const MAX_IMAGES_PER_MESSAGE: usize = 10;\npub const MAX_RAW_IMAGE_INTAKE_BYTES: usize = 20 * 1024 * 1024;\n",
            "MAX_IMAGE_FILE_BYTES"
        ),
        vec![1]
    );
    assert!(
        find_const_def(
            "pub use agent_core::{DEFAULT_API_PATH_PREFIX, MAX_IMAGE_FILE_BYTES, MAX_MODEL_ID_CHARS};\n",
            "MAX_MODEL_ID_CHARS"
        )
        .is_empty()
    );
    assert!(
        find_const_def(
            "pub use agent_core::{DEFAULT_API_PATH_PREFIX, MAX_IMAGE_FILE_BYTES, MAX_MODEL_ID_CHARS};\n",
            "MAX_IMAGE_FILE_BYTES"
        )
        .is_empty()
    );
    assert!(
        find_const_def(
            "pub use agent_core::{DEFAULT_API_PATH_PREFIX, MAX_IMAGE_FILE_BYTES, MAX_MODEL_ID_CHARS};\n",
            "DEFAULT_API_PATH_PREFIX"
        )
        .is_empty()
    );
}

#[test]
fn workspace_anti_copy_and_provider_common_single_source_guards_hold() {
    let root = workspace_root();
    let manifests = load_workspace_prod_manifests(&root);

    // G-07: security-redact / workspace-sandbox / command-guard 唯一真相源
    type AntiCopyRule = (&'static str, &'static str, fn(&str) -> bool);
    let anti_copy_rules: &[AntiCopyRule] = &[
        (
            "security-redact",
            "底层凭据扫描器只能定义在 crates/security-redact 中",
            |n| FORBIDDEN_SCANNER_FNS.contains(&n),
        ),
        (
            "workspace-sandbox",
            "路径归一化与禁用模式匹配只能定义在 crates/workspace-sandbox 中",
            |n| FORBIDDEN_PATH_HELPER_FNS.contains(&n),
        ),
        (
            "command-guard",
            "跨平台命令词法与安全前缀分类只能定义在 crates/command-guard 中",
            is_forbidden_command_lexer_fn,
        ),
    ];
    for &(owner, msg, matcher) in anti_copy_rules {
        let mut scanned = 0usize;
        let mut offending = Vec::new();
        for dir in workspace_src_dirs_except(&root, owner) {
            for file in rust_files(&dir) {
                scanned += 1;
                let src = std::fs::read_to_string(&file).expect("读取源码失败");
                for (line, func) in find_fn_defs_matching(&src, matcher) {
                    offending.push(format!("{}:{line}: fn {func}", file.display()));
                }
            }
        }
        assert!(scanned > 0, "未扫描到任何工作区源码文件");
        assert!(offending.is_empty(), "{msg}，发现重复定义：{offending:#?}");
    }

    // G-08: 所有 provider-* 依赖 provider-common 且不重定义公共函数与 MAX_MODEL_ID_CHARS
    let provider_names: Vec<&String> = manifests
        .keys()
        .filter(|name| name.starts_with("provider-") && name.as_str() != "provider-common")
        .collect();
    assert!(
        provider_names.len() >= 3,
        "工作区应至少存在三个协议 provider crate，实际：{provider_names:?}"
    );
    let missing = missing_provider_common_dep(&manifests);
    assert!(
        missing.is_empty(),
        "以下 provider crate 缺失 provider-common 生产依赖（G-08）：{missing:#?}"
    );

    let mut dup_fns = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !name.starts_with("provider-") || name == "provider-common" {
            continue;
        }
        let src_dir = dir.join("src");
        for file in rust_files(&src_dir) {
            let source = std::fs::read_to_string(&file).expect("读取源码失败");
            for (line, func) in
                find_fn_defs_matching(&source, |n| FORBIDDEN_SHARED_PROVIDER_FNS.contains(&n))
            {
                dup_fns.push(format!("{}:{line}: fn {func}", file.display()));
            }
        }
    }
    assert!(
        dup_fns.is_empty(),
        "provider-* 生产源码不得重定义已下沉至 provider-common 的公共传输/重试/脱敏函数（G-08）：{dup_fns:#?}"
    );

    // ADR-0029 / ADR-0030 / T-112 / T-122: 模型原语与图片限制常量唯一真相源为 crates/agent-core
    let mut dup_core_primitives = Vec::new();
    for dir in workspace_src_dirs_except(&root, "agent-core") {
        for file in rust_files(&dir) {
            let source = std::fs::read_to_string(&file).expect("读取源码失败");
            for const_name in [
                "MAX_MODEL_ID_CHARS",
                "DEFAULT_API_PATH_PREFIX",
                "MAX_IMAGE_FILE_BYTES",
                "MAX_IMAGES_PER_MESSAGE",
                "MAX_RAW_IMAGE_INTAKE_BYTES",
            ] {
                for line in find_const_def(&source, const_name) {
                    dup_core_primitives
                        .push(format!("{}:{line}: const {const_name}", file.display()));
                }
            }
            for (line, func) in find_fn_defs_matching(&source, |n| n == "normalize_model_id") {
                dup_core_primitives.push(format!("{}:{line}: fn {func}", file.display()));
            }
        }
    }
    assert!(
        dup_core_primitives.is_empty(),
        "MAX_MODEL_ID_CHARS / DEFAULT_API_PATH_PREFIX / MAX_IMAGE_FILE_BYTES / MAX_IMAGES_PER_MESSAGE / MAX_RAW_IMAGE_INTAKE_BYTES / normalize_model_id 唯一真相源为 crates/agent-core，发现重复定义：{dup_core_primitives:#?}"
    );
    let tool_fs_read_src = std::fs::read_to_string(root.join("crates/tool-fs/src/read.rs"))
        .expect("读取 tool-fs/src/read.rs 失败");
    assert!(
        !find_ident_refs(&tool_fs_read_src, "MAX_IMAGE_FILE_BYTES").is_empty(),
        "crates/tool-fs/src/read.rs 必须复用 agent_core::MAX_IMAGE_FILE_BYTES"
    );
}

#[test]
fn approval_policy_prod_sources_have_no_hardcoded_builtin_tool_names() {
    let files = rust_files(&workspace_root().join("crates/approval-policy/src"));
    assert!(!files.is_empty(), "approval-policy/src 文件列表不应为空");

    let mut offending = Vec::new();
    for file in files {
        let src = std::fs::read_to_string(&file).expect("读取源码失败");
        for (line, item) in find_hardcoded_builtin_tool_refs(&src) {
            offending.push(format!("{}:{line}: {item}", file.display()));
        }
    }
    assert!(
        offending.is_empty(),
        "crates/approval-policy/src 生产代码禁止硬编码内置工具名字面量或常量（G-11）：{offending:#?}"
    );
}

#[test]
fn g12_poison_guard_survives_field_and_param_cfg_test_boundaries() {
    // 结构体字段、枚举变体与函数参数上的 #[cfg(test)] 剥离后，后续生产违规仍必须被守卫检出。
    let field_and_param_cfg = "\
pub struct State {
    #[cfg(test)]
    pub test_map: std::collections::HashMap<String, Vec<i32>>,
    pub lock: Mutex<()>,
    #[cfg(test)]
    pub last_flag: bool
}
pub enum Kind {
    #[cfg(test)]
    Mock { x: i32 },
    Real,
}
pub fn run(a: i32, #[cfg(test)] hook: Option<fn() -> i32>) {
    let _g = m.lock().unwrap_or_else(|p| p.into_inner());
}
";
    assert_eq!(
        find_scattered_poison_recoveries(field_and_param_cfg),
        vec![(14, "unwrap_or_else(...into_inner)".to_owned())]
    );
}

#[test]
fn workspace_tests_share_single_rust_lexer_crate() {
    let root = workspace_root();
    let mut scan_dirs = vec![root.join("src-tauri/tests")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if dir.is_dir() && name != "test-rust-lexer" {
            scan_dirs.push(dir.join("tests"));
        }
    }
    let mut duplicates = Vec::new();
    let mut scanned = 0usize;
    for tests_dir in scan_dirs {
        for file in rust_files(&tests_dir) {
            scanned += 1;
            let src = std::fs::read_to_string(&file).expect("读取测试源码失败");
            for (line, func) in find_fn_defs_matching(&src, |n| DUPLICATE_LEXER_FNS.contains(&n)) {
                duplicates.push(format!("{}:{line}: fn {func}", file.display()));
            }
        }
    }
    assert!(scanned >= 10, "应扫描到全仓集成测试文件");
    assert!(
        duplicates.is_empty(),
        "全仓测试须复用 test-rust-lexer crate，禁止重复定义词法器：{duplicates:#?}"
    );

    let fake_dup = "fn tokenize() {}\nfn strip_cfg_test_items() {}\nfn ok_helper() {}\n";
    let caught: Vec<String> = find_fn_defs_matching(fake_dup, |n| DUPLICATE_LEXER_FNS.contains(&n))
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    assert_eq!(caught, ["tokenize", "strip_cfg_test_items"]);
}

#[test]
fn g12_poison_recovery_and_let_underscore_allows_are_centralized() {
    // 负向样例：散落 PoisonError / unwrap_or_else(...into_inner) 与新增 allow(clippy::let_underscore_must_use) 必须被拦截。
    let bad_poison = "\
let g1 = m.lock().unwrap_or_else(|p| p.into_inner());
let g2 = rw.read().unwrap_or_else(PoisonError::into_inner);
let g3 = rw.write().unwrap_or_else(|e| e.into_inner());
let g4: PoisonError<u8>;
";
    assert_eq!(
        find_scattered_poison_recoveries(bad_poison),
        vec![
            (1, "unwrap_or_else(...into_inner)".to_owned()),
            (2, "unwrap_or_else(...into_inner)".to_owned()),
            (3, "unwrap_or_else(...into_inner)".to_owned()),
            (4, "PoisonError".to_owned()),
        ]
    );
    assert!(
        find_scattered_poison_recoveries(
            "// m.lock().unwrap_or_else(|p| p.into_inner())\nlet g = lock_unpoisoned(&m);\nlet buf = writer.into_inner();\n#[cfg(test)]\nmod t { fn f() { let _ = m.lock().unwrap_or_else(|p| p.into_inner()); } }\n"
        )
        .is_empty()
    );

    let bad_allow = "\
#[allow(clippy::let_underscore_must_use)]
fn a() {}
#![expect(clippy::let_underscore_must_use)]
#[allow(clippy::restriction)]
fn b() {}
#[allow(warnings)]
fn c() {}
";
    assert_eq!(
        find_let_underscore_must_use_allows(bad_allow),
        vec![1, 3, 4, 6]
    );
    assert!(
        find_let_underscore_must_use_allows(
            "// #[allow(clippy::let_underscore_must_use)]\n#[cfg(test)]\n#[allow(clippy::let_underscore_must_use)]\nfn t() {}\n"
        )
        .is_empty()
    );
    assert!(has_prod_let_underscore_must_use_deny(
        "#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]\npub fn ok() {}\n"
    ));
    assert!(!has_prod_let_underscore_must_use_deny(
        "// #![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]\npub fn missing() {}\n"
    ));
    assert!(!has_prod_let_underscore_must_use_deny(
        "#[cfg_attr(not(test), deny(clippy::let_underscore_must_use))]\npub fn outer_only() {}\n"
    ));
    assert!(!has_prod_let_underscore_must_use_deny(
        "mod inner { #![cfg_attr(not(test), deny(clippy::let_underscore_must_use))] }\npub fn root_bypass() {}\n"
    ));

    // 正/负向样例：自定义 [lib]/[[bin]] path 与 src/bin/** 自动发现均须被枚举。
    let fake_crate =
        std::env::temp_dir().join(format!("zach-agent-g12-entrypoints-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake_crate);
    std::fs::create_dir_all(fake_crate.join("src/bin/nested")).expect("建临时目录失败");
    std::fs::write(
        fake_crate.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[lib]\npath = \"src/custom_lib.rs\"\n[[bin]]\nname = \"cli\"\npath = \"src/custom_bin.rs\"\n",
    )
    .expect("写临时 Cargo.toml 失败");
    std::fs::write(fake_crate.join("src/custom_lib.rs"), "").expect("写 custom_lib 失败");
    std::fs::write(fake_crate.join("src/custom_bin.rs"), "").expect("写 custom_bin 失败");
    std::fs::write(fake_crate.join("src/bin/helper.rs"), "").expect("写 helper 失败");
    std::fs::write(fake_crate.join("src/bin/nested/main.rs"), "").expect("写 nested 失败");
    let found_fake: Vec<String> = collect_member_prod_entrypoints(&fake_crate)
        .into_iter()
        .map(|p| {
            p.strip_prefix(&fake_crate)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let _ = std::fs::remove_dir_all(&fake_crate);
    assert_eq!(
        found_fake,
        vec![
            "src/bin/helper.rs",
            "src/bin/nested/main.rs",
            "src/custom_bin.rs",
            "src/custom_lib.rs",
        ]
    );

    // 真仓全量生产源码扫描（按根 Cargo.toml [workspace].members 动态解析，覆盖 crates/* 与非 crates/* 成员及全部 lib/bin 入口）。
    let root = workspace_root();
    let mut poison_hits = Vec::new();
    let mut allow_hits = Vec::new();
    let mut missing_crate_denies = Vec::new();

    let entrypoints = workspace_prod_target_entrypoints(&root);
    assert!(
        entrypoints.len() >= 20,
        "workspace 生产目标入口扫描结果异常偏少：{}",
        entrypoints.len()
    );
    for entry_file in entrypoints {
        let rel = entry_file
            .strip_prefix(&root)
            .unwrap_or(&entry_file)
            .to_string_lossy()
            .replace('\\', "/");
        let src = std::fs::read_to_string(&entry_file).expect("读取 crate 入口源码失败");
        if !has_prod_let_underscore_must_use_deny(&src) {
            missing_crate_denies.push(rel);
        }
    }

    for member_dir in workspace_member_dirs(&root) {
        let src_dir = member_dir.join("src");
        if !src_dir.is_dir() {
            continue;
        }
        for file in rust_files(&src_dir) {
            if file.file_name().and_then(|s| s.to_str()) == Some("tests.rs") {
                continue;
            }
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let src = std::fs::read_to_string(&file).expect("读取源码失败");
            if rel != "crates/agent-core/src/sync.rs" {
                for (line, what) in find_scattered_poison_recoveries(&src) {
                    poison_hits.push(format!("{rel}:{line}: {what}"));
                }
            }
            if rel != "src-tauri/src/commands.rs" {
                for line in find_let_underscore_must_use_allows(&src) {
                    allow_hits.push(format!("{rel}:{line}"));
                }
            }
        }
    }

    assert!(
        missing_crate_denies.is_empty(),
        "G-12：每个 workspace 生产目标入口（[lib] / [[bin]] / src/bin/**）必须在文件根作用域声明 #![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]，缺失：{missing_crate_denies:#?}"
    );
    assert!(
        poison_hits.is_empty(),
        "G-12：生产代码锁中毒恢复须统一调用 agent_core::{{lock,read,write}}_unpoisoned，发现散落写法：{poison_hits:#?}"
    );
    assert!(
        allow_hits.is_empty(),
        "G-12：除 src-tauri/src/commands.rs（Tauri 宏展开）外，生产代码禁止 allow/expect(clippy::let_underscore_must_use)：{allow_hits:#?}"
    );
}

#[test]
fn workspace_prod_sources_have_no_step_boundary_sentinel_or_heuristic_filter() {
    let bad = "\
impl StepTrace {
    pub(super) fn boundary(step_index: u32) -> Self { Self::new(step_index) }
}
fn run() {
    let _b = StepTrace::boundary(1);
}
fn is_step_boundary_marker() -> bool { false }
";
    assert_eq!(
        find_boundary_sentinel_refs(bad, true),
        vec![
            (2, "fn boundary".to_owned()),
            (5, "StepTrace::boundary".to_owned()),
            (7, "is_step_boundary_marker".to_owned()),
        ]
    );
    assert!(
        find_boundary_sentinel_refs(
            "// StepTrace::boundary & is_step_boundary_marker\nconst DOC: &str = \"StepTrace::boundary\";\n#[cfg(test)]\nmod t { fn is_step_boundary_marker() {} }\n",
            true
        )
        .is_empty()
    );

    let root = workspace_root();
    let mut scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        if dir.is_dir() {
            scan_dirs.push(dir.join("src"));
        }
    }

    let mut offending = Vec::new();
    let mut scanned = 0usize;
    for dir in scan_dirs {
        for file in rust_files(&dir) {
            if file.file_name().and_then(|s| s.to_str()) == Some("tests.rs") {
                continue;
            }
            scanned += 1;
            let rel = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let src = std::fs::read_to_string(&file).expect("读取源码失败");
            let check_fn_boundary = rel.starts_with("crates/agent-core/src/runtime/");
            for (line, what) in find_boundary_sentinel_refs(&src, check_fn_boundary) {
                offending.push(format!("{rel}:{line}: {what}"));
            }
        }
    }
    assert!(scanned >= 10, "应扫描全仓生产源文件");
    assert!(
        offending.is_empty(),
        "ADR-0024 第 2 节：全仓生产代码禁止残留或回潮 StepTrace::boundary / is_step_boundary_marker：{offending:#?}"
    );
}

#[test]
fn command_guard_shares_single_program_name_normalizer() {
    let bad = "\
fn normalize_program_base(raw: &str) -> String { raw.strip_suffix(\".exe\").unwrap_or(raw).to_owned() }
let s = raw.strip_suffix(\".cmd\");
#[cfg(test)]
mod tests { fn helper() { let _ = \".exe\"; } }
";
    assert_eq!(
        find_duplicate_program_normalizer_refs(bad),
        vec![
            (1, "fn normalize_program_base".to_owned()),
            (1, "\".exe\"".to_owned()),
            (2, "\".cmd\"".to_owned()),
        ]
    );
    assert!(
        find_duplicate_program_normalizer_refs(
            "// \".exe\" fn normalize_program_base\nlet x = normalize_program_name(first);\n"
        )
        .is_empty()
    );

    let root = workspace_root();
    let cg_src = root.join("crates/command-guard/src");
    let mut dup = Vec::new();
    for file in rust_files(&cg_src) {
        let rel = file
            .strip_prefix(&cg_src)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "unwrap.rs" || rel == "tests.rs" || rel.ends_with("/tests.rs") {
            continue;
        }
        let src = std::fs::read_to_string(&file).expect("读取 command-guard 源码失败");
        for (line, what) in find_duplicate_program_normalizer_refs(&src) {
            dup.push(format!("{rel}:{line}: {what}"));
        }
    }
    assert!(
        dup.is_empty(),
        "G-07：command-guard 内程序名后缀剥离唯一真相源为 unwrap::normalize_program_name，发现重复实现：{dup:#?}"
    );

    let whitelist_src =
        std::fs::read_to_string(cg_src.join("whitelist.rs")).expect("读取 whitelist.rs 失败");
    assert!(
        !find_ident_refs(&whitelist_src, "normalize_program_name").is_empty(),
        "whitelist.rs 必须复用 unwrap::normalize_program_name"
    );
}
