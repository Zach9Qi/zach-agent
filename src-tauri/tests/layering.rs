//! 桌面壳内部分层的结构测试：`commands` 是唯一的 IPC 入口层。
//!
//! 约束（见 docs/architecture/overview.md 分层规则）：
//! - `#[tauri::command]` 只能写在 `src/commands.rs` 或 `src/commands/` 下，IPC 入口不散落到组装层；
//! - `commands` 模块在 crate 内私有（`mod commands;`），对外只通过 lib.rs 的显式 `pub use`
//!   暴露需要的项，避免新增的入口函数自动变成公开 API；
//! - 凭据模块 `src/keychain.rs` 不得使用文件系统或日志/打印 API，密钥只交给系统钥匙串（T-011）；
//! - 业务模块不得直接引用 `storage_sqlite`，`approval.rs` 运行期作用域禁硬编码内置工具名（G-11）；
//! - 适配器配置构造器唯一真相源与 `commands.rs` 禁手写 `let _ =`（G-12）。
//!
//! 共享唯一一份 `common::rust_lexer` 词法器；每条检查先用故意违规的样例证明拦得住，再对真实源码断言干净。

use std::path::{Path, PathBuf};

use super::common::rust_lexer::{TokKind, code_tokens, matching_close, prod_tokens, rust_files};

const COMMANDS_HINT: &str = "IPC 入口只能放在 src-tauri/src/commands.rs 或 src-tauri/src/commands/ 下：\
     把这个 #[tauri::command] 函数移进 commands 模块，组装层只负责注册 handler";

const VISIBILITY_HINT: &str = "commands 模块必须在 lib.rs 里私有声明为 `mod commands;`，\
     需要给测试或其他 crate 用的项在 lib.rs 里逐个 `pub use commands::xxx`；\
     不能用 `pub use commands::*`、`pub use commands;` 或 `pub use commands::{self, ..}` 整体导出";

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn agent_runtime_src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/agent-runtime/src")
}

/// 判断相对 `src/` 的路径是否属于 commands 模块。
fn is_commands_module(relative: &Path) -> bool {
    let mut parts = relative.components();
    match parts.next().and_then(|c| c.as_os_str().to_str()) {
        Some("commands.rs") => parts.next().is_none(),
        Some("commands") => parts.next().is_some(),
        _ => false,
    }
}

/// 从 `open`（一个开括号）找到与之配对的闭括号下标；没有配对时返回 `toks.len()`。
fn matching_close_str(toks: &[(usize, String)], open: usize) -> usize {
    let (left, right) = match toks[open].1.as_str() {
        "[" => ("[", "]"),
        "(" => ("(", ")"),
        _ => ("{", "}"),
    };
    let mut depth = 0usize;
    for (i, (_, t)) in toks.iter().enumerate().skip(open) {
        if t == left {
            depth += 1;
        } else if t == right {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    toks.len()
}

/// 属性体（不含 `#[` 和 `]`）是否声明 tauri command，`cfg_attr(条件, ...)` 里的属性也算。
fn is_command_attr(body: &[(usize, String)]) -> bool {
    let words: Vec<&str> = body.iter().map(|(_, t)| t.as_str()).collect();
    let path = words.strip_prefix(&["::"]).unwrap_or(&words);
    let rest = if path.starts_with(&["tauri", "::", "command"]) {
        Some(&path[3..])
    } else if path.first() == Some(&"command") {
        Some(&path[1..])
    } else {
        None
    };
    if let Some(rest) = rest {
        // 后面只能是结尾或参数列表；`command_foo` 是一个完整标识符，不会走到这里。
        return rest.is_empty() || rest[0] == "(";
    }
    if words.first() == Some(&"cfg_attr") && words.get(1) == Some(&"(") {
        let close = matching_close_str(body, 1).min(body.len());
        let mut depth = 0usize;
        let mut item_start = None;
        for i in 2..close {
            match body[i].1.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                "," if depth == 0 => {
                    // 第一个逗号之前是条件，之后每一项是一个属性。
                    if let Some(s) = item_start
                        && is_command_attr(&body[s..i])
                    {
                        return true;
                    }
                    item_start = Some(i + 1);
                }
                _ => {}
            }
        }
        return item_start.is_some_and(|s| s < close && is_command_attr(&body[s..close]));
    }
    false
}

/// 返回源码中声明 tauri command 的属性所在行号（属性跨行时取 `#` 所在行）。
fn command_attribute_lines(source: &str) -> Vec<usize> {
    let toks = code_tokens(source);
    let mut lines = Vec::new();
    let mut i = 0;
    while i + 1 < toks.len() {
        if toks[i].1 == "#" && toks[i + 1].1 == "[" {
            let close = matching_close_str(&toks, i + 1);
            if is_command_attr(&toks[i + 2..close.min(toks.len())]) {
                lines.push(toks[i].0);
            }
            i = close + 1;
        } else {
            i += 1;
        }
    }
    lines
}

/// `toks[at]` 前面是否紧跟可见性修饰（`pub`、`pub(crate)`、`pub(super)` 等）。
fn preceded_by_pub(toks: &[(usize, String)], at: usize) -> bool {
    let Some(prev) = at.checked_sub(1) else {
        return false;
    };
    if toks[prev].1 == "pub" {
        return true;
    }
    if toks[prev].1 == ")" {
        // 向前找配对的 "("，再看它前面是不是 pub。
        let mut depth = 0usize;
        for j in (0..=prev).rev() {
            match toks[j].1.as_str() {
                ")" => depth += 1,
                "(" => {
                    depth -= 1;
                    if depth == 0 {
                        return j > 0 && toks[j - 1].1 == "pub";
                    }
                }
                _ => {}
            }
        }
    }
    false
}

/// 找出 `mod commands;` / `mod commands {` 声明，返回每处是否带可见性修饰。
fn commands_declarations(lib_source: &str) -> Vec<bool> {
    let toks = code_tokens(lib_source);
    (0..toks.len().saturating_sub(2))
        .filter(|&i| {
            toks[i].1 == "mod"
                && toks[i + 1].1 == "commands"
                && matches!(toks[i + 2].1.as_str(), ";" | "{")
        })
        .map(|i| preceded_by_pub(&toks, i))
        .collect()
}

/// lib.rs 里 commands 模块的声明是否公开（`pub mod commands`、`pub(crate) mod commands` 等）。
/// `pub(crate)` 也算：它让 crate 内任何地方都能绕过 lib.rs 的显式导出。
fn commands_declared_public(lib_source: &str) -> bool {
    commands_declarations(lib_source).contains(&true)
}

fn commands_declared_private(lib_source: &str) -> bool {
    commands_declarations(lib_source).contains(&false)
}

/// 是否用公开的 `use` 把 commands 整体导出：`pub use commands::*`、`pub use commands;`、
/// `pub use commands as x`、`pub use crate::{commands, ..}`、`pub use commands::{self, ..}` 等。
/// 这些写法会让 commands 里新增的 pub 项自动变成公开 API，等于绕过“逐项 pub use”。
fn commands_reexported_wholesale(lib_source: &str) -> bool {
    let toks = code_tokens(lib_source);
    for (u, (_, t)) in toks.iter().enumerate() {
        if t != "use" || !preceded_by_pub(&toks, u) {
            continue;
        }
        let end = toks[u..]
            .iter()
            .position(|(_, t)| t == ";")
            .map_or(toks.len(), |p| u + p);
        let tree = &toks[u + 1..end];
        for k in 0..tree.len() {
            let prev_ok = k == 0 || matches!(tree[k - 1].1.as_str(), "::" | "{" | ",");
            if tree[k].1 != "commands" || !prev_ok {
                continue;
            }
            match tree.get(k + 1).map(|(_, t)| t.as_str()) {
                None | Some("," | "}" | "as") => return true,
                Some("::") => match tree.get(k + 2).map(|(_, t)| t.as_str()) {
                    Some("*") => return true,
                    Some("{") => {
                        let close = matching_close_str(tree, k + 2).min(tree.len());
                        if tree[k + 3..close]
                            .iter()
                            .any(|(_, t)| t == "*" || t == "self")
                        {
                            return true;
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
    false
}

/// 凭据模块禁用的文件系统与输出 API：密钥只能交给钥匙串，不得落盘或进日志（T-011）。
const CREDENTIAL_FORBIDDEN: &[&str] = &[
    "fs",
    "File",
    "OpenOptions",
    "print",
    "println",
    "eprint",
    "eprintln",
    "dbg",
    "log",
    "tracing",
];

const CREDENTIAL_HINT: &str = "src-tauri/src/keychain.rs 不得使用文件系统或日志/打印 API：     密钥只交给系统钥匙串，不写本地回退文件，诊断信息走 CoreError 的固定文案";

/// 返回源码中出现禁用标识符的位置（行号、标识符）；注释与字符串内容不计。
fn forbidden_credential_tokens(source: &str) -> Vec<(usize, String)> {
    code_tokens(source)
        .into_iter()
        .filter(|(_, t)| CREDENTIAL_FORBIDDEN.contains(&t.as_str()))
        .collect()
}

/// 返回源码（已去注释与字符串内容）中出现 `storage_sqlite` 标识符的行号。
fn storage_sqlite_ident_lines(source: &str) -> Vec<usize> {
    code_tokens(source)
        .into_iter()
        .filter(|(_, t)| t == "storage_sqlite")
        .map(|(line, _)| line)
        .collect()
}

/// 返回生产源码中出现手写 `let _ =` 或 `let _: ... =` 的行号（配合 `commands.rs` 宏豁免防手写吞错，G-12）。
fn manual_let_underscore_lines(source: &str) -> Vec<usize> {
    let toks = prod_tokens(source);
    let mut lines = Vec::new();
    for i in 0..toks.len().saturating_sub(2) {
        if toks[i].kind != TokKind::Ident("let".to_owned()) {
            continue;
        }
        let pat_idx = if toks[i + 1].kind == TokKind::Ident("mut".to_owned()) {
            i + 2
        } else {
            i + 1
        };
        if toks
            .get(pat_idx)
            .is_some_and(|t| t.kind == TokKind::Ident("_".to_owned()))
            && toks
                .get(pat_idx + 1)
                .is_some_and(|t| matches!(t.kind, TokKind::Punct('=') | TokKind::Punct(':')))
        {
            lines.push(toks[i].line);
        }
    }
    lines
}

#[test]
fn commands_module_path_rule() {
    assert!(is_commands_module(Path::new("commands.rs")));
    assert!(is_commands_module(Path::new("commands/session.rs")));
    assert!(is_commands_module(Path::new("commands/mod.rs")));
    assert!(!is_commands_module(Path::new("lib.rs")));
    assert!(!is_commands_module(Path::new("app/commands.rs")));
    assert!(!is_commands_module(Path::new("commands_extra.rs")));
}

#[test]
fn command_attribute_detection_on_samples() {
    let sample = "\
//! 这里不写 #[tauri::command]
#[tauri::command]
pub fn a() {}
    #[ tauri :: command ( rename_all = \"snake_case\" ) ]
pub async fn b() {}
#[command]
fn c() {}
#[derive(Debug)]
struct D;
";
    assert_eq!(command_attribute_lines(sample), [2, 4, 6]);
}

#[test]
fn command_attribute_detection_covers_bypass_forms() {
    // 审查 T-002 首轮发现的绕过写法：全局路径、cfg_attr 包裹、同行多属性、跨行属性。
    let sample = "\
#[::tauri::command]
fn a() {}
#[cfg_attr(desktop, tauri::command)]
fn b() {}
#[must_use] #[tauri::command]
fn c() -> u8 { 0 }
#[tauri::command(
    rename_all = \"snake_case\"
)]
fn d() {}
#[cfg_attr(desktop, command)]
fn e() {}
";
    assert_eq!(command_attribute_lines(sample), [1, 3, 5, 7, 11]);
}

#[test]
fn command_attribute_detection_ignores_lookalikes() {
    let sample = "\
#[command_foo]
fn a() {}
#[derive(Debug)] // 由 #[tauri::command] 调用
struct B;
/* #[tauri::command] 块注释内也不算 */
const DOC: &str = \"#[tauri::command]\";
const RAW: &str = r#\"#[tauri::command]\"#;
#[serde(rename = \"tauri::command\")]
struct C;
";
    assert!(
        command_attribute_lines(sample).is_empty(),
        "{:?}",
        command_attribute_lines(sample)
    );
}

#[test]
fn rust_lexer_handles_escaped_single_quote_and_raw_strings() {
    // D-002：'\'' / b'\'' 后紧邻 ',' 与 '"' 时不得失步吞掉后续违规引用；r"..." 内文本不得误报。
    let sample = "\
let pair = ['\\'','\"']; let _ = storage_sqlite::open();
let bytes = [b'\\'',b'\"']; let _ = storage_sqlite::open();
let raw = r\"storage_sqlite::open()\";
";
    assert_eq!(storage_sqlite_ident_lines(sample), [1, 2]);
}

#[test]
fn commands_visibility_detection_on_samples() {
    assert!(commands_declared_public("pub mod commands;\n"));
    assert!(commands_declared_public("pub(crate) mod commands;\n"));
    assert!(!commands_declared_public(
        "mod commands;\npub use commands::app_info;\n"
    ));
    assert!(!commands_declared_public(
        "// pub mod commands;\nmod commands;\n"
    ));
    assert!(commands_declared_private("mod commands;\n"));
    assert!(!commands_declared_private("pub mod commands;\n"));
}

#[test]
fn commands_visibility_tolerates_trailing_comments_and_attributes() {
    assert!(commands_declared_private("mod commands; // IPC 入口\n"));
    assert!(commands_declared_private(
        "#[cfg(desktop)]\nmod commands;\n"
    ));
    assert!(commands_declared_public(
        "#[cfg(desktop)] pub mod commands;\n"
    ));
    assert!(!commands_declared_public(
        "mod commands; // 不要写成 pub mod commands\n"
    ));
}

#[test]
fn wholesale_reexport_detection_on_samples() {
    // 审查 T-002 首轮：`pub use commands::*` 等写法让 commands 的新增项自动公开。
    let violations = [
        "mod commands;\npub use commands::*;\n",
        "mod commands;\npub use crate::commands::*;\n",
        "mod commands;\npub use self::commands::*;\n",
        "mod commands;\npub(crate) use commands::*;\n",
        "mod commands;\npub use commands;\n",
        "mod commands;\npub use commands as ipc;\n",
        "mod commands;\npub use crate::{commands, other};\n",
        "mod commands;\npub use commands::{self, app_info};\n",
        "mod commands;\npub use commands::{\n    app_info,\n    *,\n};\n",
    ];
    for sample in violations {
        assert!(commands_reexported_wholesale(sample), "应拦截：{sample}");
    }
    let allowed = [
        "mod commands;\npub use commands::{AppInfo, app_info};\n",
        "mod commands;\npub use commands::app_info; // 不要写成 pub use commands::*\n",
        "mod commands;\nuse commands::*;\n",
        "mod commands;\npub use my_commands::*;\n",
    ];
    for sample in allowed {
        assert!(!commands_reexported_wholesale(sample), "不应拦截：{sample}");
    }
}

#[test]
fn tauri_commands_live_only_in_commands_module() {
    let root = src_dir();
    let mut offending = Vec::new();
    for file in rust_files(&root) {
        let relative = file.strip_prefix(&root).expect("文件不在 src 下");
        if is_commands_module(relative) {
            continue;
        }
        let text = std::fs::read_to_string(&file).expect("读取源码失败");
        for line in command_attribute_lines(&text) {
            offending.push(format!("{}:{line}", file.display()));
        }
    }
    assert!(
        offending.is_empty(),
        "{COMMANDS_HINT}。违规位置：{offending:#?}"
    );
}

#[test]
fn commands_module_is_private_in_lib() {
    let lib = std::fs::read_to_string(src_dir().join("lib.rs")).expect("读取 lib.rs 失败");
    assert!(!commands_declared_public(&lib), "{VISIBILITY_HINT}");
    assert!(commands_declared_private(&lib), "{VISIBILITY_HINT}");
    assert!(!commands_reexported_wholesale(&lib), "{VISIBILITY_HINT}");
}

#[test]
fn commands_module_has_no_manual_let_underscore() {
    let bad = "\
pub fn a() { let _ = fallible(); }
pub fn b() { let _: Result<(), ()> = fallible(); }
pub fn c() { let mut _ = fallible(); }
";
    assert_eq!(manual_let_underscore_lines(bad), vec![1, 2, 3]);
    assert!(
        manual_let_underscore_lines(
            "// let _ = ok();\nconst S: &str = \"let _: () = 1\";\n#[cfg(test)]\nmod tests { fn t() { let _ = 1; } }\n"
        )
        .is_empty()
    );
    let commands =
        std::fs::read_to_string(src_dir().join("commands.rs")).expect("读取 commands.rs 失败");
    let hits = manual_let_underscore_lines(&commands);
    assert!(
        hits.is_empty(),
        "commands.rs 因 Tauri 宏展开豁免 clippy::let_underscore_must_use，但手写生产代码禁止出现 `let _ =` / `let _: ... =`（G-12）：{hits:?}"
    );
}

#[test]
fn credential_forbidden_api_detection_on_samples() {
    let violations = [
        "use std::fs;\n",
        "std::fs::write(path, secret);\n",
        "let f = File::create(p)?;\n",
        "OpenOptions::new().append(true);\n",
        "println!(\"{secret}\");\n",
        "eprintln!(\"x\");\n",
        "dbg!(secret);\n",
        "log::debug!(\"x\");\n",
        "tracing::info!(\"x\");\n",
    ];
    for sample in violations {
        assert!(
            !forbidden_credential_tokens(sample).is_empty(),
            "应拦截：{sample}"
        );
    }
    let allowed = [
        "// 不写 std::fs 文件，也不 println!\n",
        "let msg = \"File not found\";\n",
        "f.debug_struct(\"KeychainCredentialStore\");\n",
        "let profile = filesystem_free();\n",
    ];
    for sample in allowed {
        assert!(
            forbidden_credential_tokens(sample).is_empty(),
            "不应拦截：{sample}"
        );
    }
}

#[test]
fn keychain_module_has_no_filesystem_or_logging() {
    let path = src_dir().join("keychain.rs");
    let text = std::fs::read_to_string(&path).expect("读取 keychain.rs 失败");
    let hits = forbidden_credential_tokens(&text);
    assert!(hits.is_empty(), "{CREDENTIAL_HINT}。违规位置：{hits:?}");
}

#[test]
fn storage_sqlite_boundary_detection_on_samples() {
    let bad = "use storage_sqlite::redact_text;\nlet x = storage_sqlite::REDACTED;\n";
    assert_eq!(storage_sqlite_ident_lines(bad), vec![1, 2]);

    let allowed = "\
/// 注释中提及 storage_sqlite::SqliteStorage 不应误报。
let note = \"storage_sqlite::redact_text\";
use security_redact::redact_text;
";
    assert!(storage_sqlite_ident_lines(allowed).is_empty());
}

#[test]
fn non_bootstrap_tauri_modules_do_not_reference_storage_sqlite() {
    let root = src_dir();
    let mut offending = Vec::new();
    for file in rust_files(&root) {
        let relative = file.strip_prefix(&root).expect("文件不在 src 下");
        if relative == Path::new("lib.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&file).expect("读取源码失败");
        for line in storage_sqlite_ident_lines(&text) {
            offending.push(format!("{}:{line}", file.display()));
        }
    }
    let runtime_root = agent_runtime_src_dir();
    for file in rust_files(&runtime_root) {
        let text = std::fs::read_to_string(&file).expect("读取 agent-runtime 源码失败");
        for line in storage_sqlite_ident_lines(&text) {
            offending.push(format!("{}:{line}", file.display()));
        }
    }
    assert!(
        offending.is_empty(),
        "src-tauri 业务模块与 agent-runtime 均不得直接引用 storage_sqlite（仅 lib.rs 装配存储实例，脱敏改用 security_redact）：{offending:#?}"
    );
}

#[test]
fn tauri_desktop_shell_only_contains_shell_modules() {
    let root = src_dir();
    let mut actual: Vec<String> = rust_files(&root)
        .into_iter()
        .map(|file| {
            file.strip_prefix(&root)
                .expect("文件不在 src 下")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    actual.sort();
    assert_eq!(
        actual,
        vec![
            "commands.rs",
            "keychain.rs",
            "lib.rs",
            "main.rs",
            "navigation.rs",
        ],
        "src-tauri/src/ 仅允许保留纯桌面薄壳模块，领域子系统须归属 crates/agent-runtime/src/"
    );
}

// --- G-11：审批运行期作用域禁止硬编码内置工具名字面量、常量或 inspect_default_command_keys 补丁 ---

const BUILTIN_TOOL_LITERALS: &[&str] = &[
    "file_read",
    "file_list",
    "file_write",
    "file_edit",
    "terminal_exec",
    "terminal_list",
    "terminal_read",
    "terminal_read_user",
    "terminal_interrupt",
];

const APPROVAL_WHITELIST_ASSEMBLY_FN: &str = "append_builtin_tool_default_rules";

const APPROVAL_REQUIRED_RUNTIME_SYMBOLS: &[&str] = &[
    "SessionApprovalStore",
    "SessionApprovalHook",
    "validate_always_upgrade",
    "is_eligible_for_session_always",
];

struct ApprovalHardcodingScan {
    whitelisted_fn_count: usize,
    seen_runtime_symbols: Vec<String>,
    violations: Vec<(usize, String)>,
}

fn scan_approval_runtime_hardcoding(source: &str) -> ApprovalHardcodingScan {
    let toks = prod_tokens(source);
    let mut whitelisted_fn_count = 0usize;
    let mut seen_runtime_symbols = Vec::new();
    let mut violations = Vec::new();
    let mut brace_depth = 0usize;
    let mut i = 0usize;

    while i < toks.len() {
        // 仅跳过顶层白名单装配函数 `fn append_builtin_tool_default_rules(...) { ... }`
        if brace_depth == 0
            && toks[i].kind == TokKind::Ident("fn".to_owned())
            && toks.get(i + 1).is_some_and(|t| {
                t.kind == TokKind::Ident(APPROVAL_WHITELIST_ASSEMBLY_FN.to_owned())
            })
        {
            whitelisted_fn_count += 1;
            i += 2;
            while i < toks.len() && toks[i].kind != TokKind::Punct('{') {
                i += 1;
            }
            if i < toks.len() {
                i = matching_close(&toks, i).saturating_add(1);
            }
            continue;
        }

        match &toks[i].kind {
            TokKind::Punct('{') => brace_depth += 1,
            TokKind::Punct('}') => brace_depth = brace_depth.saturating_sub(1),
            TokKind::StrLit(s) if BUILTIN_TOOL_LITERALS.contains(&s.as_str()) => {
                violations.push((toks[i].line, format!("\"{s}\"")));
            }
            TokKind::Ident(id) => {
                if APPROVAL_REQUIRED_RUNTIME_SYMBOLS.contains(&id.as_str())
                    && !seen_runtime_symbols.contains(id)
                {
                    seen_runtime_symbols.push(id.clone());
                }
                if id.starts_with("TOOL_FILE_")
                    || id.starts_with("TOOL_TERMINAL_")
                    || id == "TERMINAL_TOOL_NAME"
                    || id == "inspect_default_command_keys"
                {
                    violations.push((toks[i].line, id.clone()));
                }
            }
            _ => {}
        }
        i += 1;
    }

    ApprovalHardcodingScan {
        whitelisted_fn_count,
        seen_runtime_symbols,
        violations,
    }
}

#[test]
fn approval_runtime_hardcoding_detector_catches_violations_and_allows_isolated_assembly() {
    let bad = "\
use tool_fs::TOOL_FILE_READ;
fn append_builtin_tool_default_rules() {
    let ok = \"terminal_exec\";
    let _ = TOOL_FILE_WRITE;
}
pub fn is_eligible_for_session_always() -> bool {
    let q = '\"';
    name == \"terminal_exec\" || name == TOOL_TERMINAL_EXEC
}
pub fn validate_always_upgrade() {
    let _ = r#\"file_write\"#;
    config.inspect_default_command_keys = false;
}
struct SessionApprovalStore;
impl SessionApprovalStore {
    fn matches() { let _ = \"file_read\"; }
}
struct SessionApprovalHook;
impl SessionApprovalHook {
    fn evaluate_decision() { let _ = TERMINAL_TOOL_NAME; }
}
";
    let bad_scan = scan_approval_runtime_hardcoding(bad);
    assert_eq!(bad_scan.whitelisted_fn_count, 1);
    assert_eq!(
        bad_scan.violations,
        vec![
            (1, "TOOL_FILE_READ".to_owned()),
            (8, "\"terminal_exec\"".to_owned()),
            (8, "TOOL_TERMINAL_EXEC".to_owned()),
            (11, "\"file_write\"".to_owned()),
            (12, "inspect_default_command_keys".to_owned()),
            (16, "\"file_read\"".to_owned()),
            (20, "TERMINAL_TOOL_NAME".to_owned()),
        ]
    );

    let clean = "\
// 注释允许提及 \"terminal_exec\" 与 TOOL_FILE_READ 与 inspect_default_command_keys
/* 块注释允许提及 \"file_write\" 与 TOOL_TERMINAL_EXEC */
fn append_builtin_tool_default_rules() {
    use tool_fs::{TOOL_FILE_READ, TOOL_FILE_WRITE};
    let _ = \"terminal_exec\";
}
pub fn is_eligible_for_session_always() -> bool { true }
pub fn validate_always_upgrade() {}
pub struct SessionApprovalStore;
pub struct SessionApprovalHook;
#[cfg(test)]
mod tests {
    const X: &str = \"terminal_exec\";
    const Y: &str = \"file_write\";
}
";
    let clean_scan = scan_approval_runtime_hardcoding(clean);
    assert_eq!(clean_scan.whitelisted_fn_count, 1);
    assert!(clean_scan.violations.is_empty());
}

#[test]
fn approval_runtime_scope_has_no_hardcoded_builtin_tools_or_command_key_bandaid() {
    assert!(
        !src_dir().join("approval.rs").exists() && !src_dir().join("approval").exists(),
        "运行期审批子域已迁入 crates/agent-runtime/src/approval/，src-tauri/src/ 不得残留旧模块"
    );

    let approval_dir = agent_runtime_src_dir().join("approval");
    let files = rust_files(&approval_dir);
    assert!(
        !files.is_empty(),
        "crates/agent-runtime/src/approval/ 文件列表不应为空"
    );

    let mut total_whitelisted = 0usize;
    let mut seen_symbols = Vec::new();
    let mut seen_files = Vec::new();
    let mut violations = Vec::new();

    for file in files {
        let rel = file
            .strip_prefix(&approval_dir)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "tests.rs" {
            continue;
        }
        seen_files.push(rel.clone());
        let text = std::fs::read_to_string(&file).expect("读取 agent-runtime/src/approval 失败");
        let scan = scan_approval_runtime_hardcoding(&text);
        if rel == "assembly.rs" {
            assert_eq!(
                scan.whitelisted_fn_count, 1,
                "assembly.rs 必须且仅允许 1 个独立装配白名单函数 `{APPROVAL_WHITELIST_ASSEMBLY_FN}`"
            );
        } else {
            assert_eq!(
                scan.whitelisted_fn_count, 0,
                "crates/agent-runtime/src/approval/{rel} 不得声明装配白名单函数 `{APPROVAL_WHITELIST_ASSEMBLY_FN}`"
            );
        }
        total_whitelisted += scan.whitelisted_fn_count;
        for sym in scan.seen_runtime_symbols {
            if !seen_symbols.contains(&sym) {
                seen_symbols.push(sym);
            }
        }
        for (line, item) in scan.violations {
            violations.push(format!("{rel}:{line}: {item}"));
        }
    }

    for expected_file in ["mod.rs", "session.rs", "assembly.rs"] {
        assert!(
            seen_files.iter().any(|f| f == expected_file),
            "crates/agent-runtime/src/approval/ 必须包含 {expected_file}，实际={seen_files:?}"
        );
    }
    assert_eq!(
        total_whitelisted, 1,
        "crates/agent-runtime/src/approval/ 全目录仅允许 1 个白名单函数 `{APPROVAL_WHITELIST_ASSEMBLY_FN}`"
    );
    for required in APPROVAL_REQUIRED_RUNTIME_SYMBOLS {
        assert!(
            seen_symbols.iter().any(|s| s == required),
            "运行期审批符号 `{required}` 必须出现在非白名单扫描区域内（防测试空转）"
        );
    }
    assert!(
        violations.is_empty(),
        "crates/agent-runtime/src/approval/ 运行期作用域禁止硬编码内置工具名/常量或 inspect_default_command_keys 补丁：{violations:#?}"
    );
}

// --- 适配器配置构造器唯一真相源守卫（复用共享 prod_tokens） ---

fn check_adapter_config_builder_guard(sources: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    let tokenized: Vec<(String, Vec<super::common::rust_lexer::Tok>)> = sources
        .iter()
        .map(|(label, src)| (label.replace('\\', "/"), prod_tokens(src)))
        .collect();

    let mut declared_builders = Vec::new();
    let mut violations = Vec::new();

    for (label, toks) in &tokenized {
        if label == "provider_presets.rs" || label == "provider_config.rs" {
            for i in 0..toks.len().saturating_sub(1) {
                if toks[i].kind == TokKind::Ident("fn".to_owned())
                    && let TokKind::Ident(name) = &toks[i + 1].kind
                    && name.starts_with("to_")
                    && name.ends_with("_config")
                {
                    declared_builders.push((label.clone(), name.clone()));
                }
            }
        }

        if label.starts_with("runtime/") {
            for i in 0..toks.len().saturating_sub(1) {
                if let TokKind::Ident(name) = &toks[i].kind
                    && matches!(
                        name.as_str(),
                        "AnthropicConfig" | "OpenAiChatConfig" | "OpenAiResponsesConfig"
                    )
                    && toks[i + 1].kind == TokKind::Punct('{')
                {
                    violations.push(format!(
                        "{label}: 禁止在 runtime/ 中直接构造 `{name} {{ ... }}` 字面量，请统一调用 ResolvedConnection::to_*_config"
                    ));
                }
            }
        }
    }

    for (decl_file, builder_name) in &declared_builders {
        let called_in_prod = tokenized.iter().any(|(_, toks)| {
            toks.iter().enumerate().any(|(i, tok)| {
                let TokKind::Ident(id) = &tok.kind else {
                    return false;
                };
                if id != builder_name {
                    return false;
                }
                let has_call_prefix = (i >= 1 && toks[i - 1].kind == TokKind::Punct('.'))
                    || (i >= 2
                        && toks[i - 2].kind == TokKind::Punct(':')
                        && toks[i - 1].kind == TokKind::Punct(':'));
                let followed_by_paren = toks
                    .get(i + 1)
                    .is_some_and(|next| next.kind == TokKind::Punct('('));
                has_call_prefix && followed_by_paren
            })
        });
        if !called_in_prod {
            violations.push(format!(
                "{decl_file}: 适配器配置构造器 `{builder_name}` 在 src-tauri/src 生产代码中无任何调用方（死代码）"
            ));
        }
    }

    let names = declared_builders.into_iter().map(|(_, n)| n).collect();
    (names, violations)
}

#[test]
fn provider_adapter_config_builders_are_single_source_and_used() {
    // 负向样例 1：provider_config.rs 声明了仅测试调用的死构造器必须被拦住。
    let (_, dead_builder_violations) = check_adapter_config_builder_guard(&[
        (
            "provider_config.rs",
            "pub fn to_unused_config(&self) {}\n#[cfg(test)]\nmod tests { fn t() { x.to_unused_config(); } }\n",
        ),
        ("runtime/profile_ops.rs", "pub fn noop() {}\n"),
    ]);
    assert!(
        dead_builder_violations
            .iter()
            .any(|v| v.contains("to_unused_config")),
        "负向样例：生产零调用方的 to_*_config 必须被拦住，实际={dead_builder_violations:?}"
    );

    // 负向样例 2：runtime/ 中直接手写适配器配置结构体字面量（含换行）必须被拦住。
    let (_, direct_literal_violations) = check_adapter_config_builder_guard(&[(
        "runtime/profile_ops.rs",
        "pub fn bad() { let _ = OpenAiChatConfig\n { base_url: String::new() }; }\n",
    )]);
    assert!(
        direct_literal_violations
            .iter()
            .any(|v| v.contains("OpenAiChatConfig")),
        "负向样例：runtime/ 直接构造 OpenAiChatConfig 字面量必须被拦住，实际={direct_literal_violations:?}"
    );

    // 正向样例：注释与 #[cfg(test)] 内的字面量以及生产有调用方的 builder 不误报。
    let (_, clean_violations) = check_adapter_config_builder_guard(&[
        ("provider_presets.rs", "pub fn to_demo_config(&self) {}\n"),
        (
            "runtime/profile_ops.rs",
            "// AnthropicConfig { comment }\npub fn ok() { resolved.to_demo_config(); }\n#[cfg(test)]\nmod tests { fn t() { let _ = AnthropicConfig { x: 1 }; } }\n",
        ),
    ]);
    assert!(
        clean_violations.is_empty(),
        "正向样例不应误报：{clean_violations:?}"
    );

    // 真实仓库全量生产源码扫描（crates/agent-runtime/src）。
    let base = agent_runtime_src_dir();
    let files = rust_files(&base);
    let loaded: Vec<(String, String)> = files
        .iter()
        .filter(|path| path.file_name().and_then(|s| s.to_str()) != Some("tests.rs"))
        .map(|path| {
            let label = path
                .strip_prefix(&base)
                .unwrap_or(path)
                .display()
                .to_string();
            let src = std::fs::read_to_string(path).expect("读取 agent-runtime 源码失败");
            (label, src)
        })
        .collect();
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|(l, s)| (l.as_str(), s.as_str()))
        .collect();

    let (builders, violations) = check_adapter_config_builder_guard(&refs);
    for expected in [
        "to_anthropic_config",
        "to_openai_chat_config",
        "to_openai_responses_config",
    ] {
        assert!(
            builders.iter().any(|name| name == expected),
            "应声明统一适配器配置构造器 {expected}，实际={builders:?}"
        );
    }
    assert!(
        violations.is_empty(),
        "适配器配置构造器唯一真相源守卫失败:\n{}",
        violations.join("\n")
    );
}
