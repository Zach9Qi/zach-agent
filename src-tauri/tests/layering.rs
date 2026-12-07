//! 桌面壳内部分层的结构测试：`commands` 是唯一的 IPC 入口层。
//!
//! 约束（见 docs/architecture/overview.md 分层规则）：
//! - `#[tauri::command]` 只能写在 `src/commands.rs` 或 `src/commands/` 下，IPC 入口不散落到组装层；
//! - `commands` 模块在 crate 内私有（`mod commands;`），对外只通过 lib.rs 的显式 `pub use`
//!   暴露需要的项，避免新增的入口函数自动变成公开 API。
//! - 凭据模块 `src/keychain.rs` 不得使用文件系统或日志/打印 API，密钥只交给系统钥匙串（T-011）。
//!
//! 每条检查先用故意违规的样例证明拦得住，再对真实源码断言干净。

use std::path::{Path, PathBuf};

const COMMANDS_HINT: &str = "IPC 入口只能放在 src-tauri/src/commands.rs 或 src-tauri/src/commands/ 下：\
     把这个 #[tauri::command] 函数移进 commands 模块，组装层只负责注册 handler";

const VISIBILITY_HINT: &str = "commands 模块必须在 lib.rs 里私有声明为 `mod commands;`，\
     需要给测试或其他 crate 用的项在 lib.rs 里逐个 `pub use commands::xxx`；\
     不能用 `pub use commands::*`、`pub use commands;` 或 `pub use commands::{self, ..}` 整体导出";

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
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

/// 去掉行尾 `//` 注释，并把字符串字面量的内容替换为空格。
/// 只处理单行内的普通字符串和字符字面量，跨行字符串仍可能误报（见 ADR-0003）。
/// 与 crates/agent-core/tests/layering.rs 中的同名函数一致：两个 crate 的集成测试无法共享模块。
fn code_only(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut in_str = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            if c == '\\' {
                out.push_str("  ");
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
                out.push(c);
            } else {
                out.push(' ');
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            break;
        } else if c == '\'' {
            // 字符字面量 '"' 或 '\"' 不能让后面的代码被当成字符串；生命周期 'a 原样保留。
            let len = match (chars.get(i + 1), chars.get(i + 2)) {
                (Some('\\'), _) => chars[i + 2..]
                    .iter()
                    .position(|&ch| ch == '\'')
                    .map(|p| p + 3),
                (Some(_), Some('\'')) => Some(3),
                _ => None,
            };
            if let Some(len) = len {
                out.push_str(&" ".repeat(len));
                i += len;
                continue;
            }
            out.push(c);
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 去掉注释与字符串内容后切成 token：标识符、`::`、其余单个标点。每个 token 带行号。
/// 按 token 而不是按行判断，跨行语句、行尾注释和前置属性都不会影响结果。
fn tokens(source: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let chars: Vec<char> = code_only(line).chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c.is_whitespace() {
                i += 1;
            } else if is_ident(c) {
                let start = i;
                while i < chars.len() && is_ident(chars[i]) {
                    i += 1;
                }
                out.push((index + 1, chars[start..i].iter().collect()));
            } else if c == ':' && chars.get(i + 1) == Some(&':') {
                out.push((index + 1, "::".to_owned()));
                i += 2;
            } else {
                out.push((index + 1, c.to_string()));
                i += 1;
            }
        }
    }
    out
}

/// 从 `open`（一个开括号）找到与之配对的闭括号下标；没有配对时返回 `toks.len()`。
fn matching_close(toks: &[(usize, String)], open: usize) -> usize {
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
        let close = matching_close(body, 1).min(body.len());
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
    let toks = tokens(source);
    let mut lines = Vec::new();
    let mut i = 0;
    while i + 1 < toks.len() {
        if toks[i].1 == "#" && toks[i + 1].1 == "[" {
            let close = matching_close(&toks, i + 1);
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
    let toks = tokens(lib_source);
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
    let toks = tokens(lib_source);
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
                        let close = matching_close(tree, k + 2).min(tree.len());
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
    tokens(source)
        .into_iter()
        .filter(|(_, t)| CREDENTIAL_FORBIDDEN.contains(&t.as_str()))
        .collect()
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("读取 {dir:?} 失败：{e}"));
    for entry in entries {
        let path = entry.expect("读取目录项失败").path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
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
const DOC: &str = \"#[tauri::command]\";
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
fn credential_forbidden_api_detection_on_samples() {
    let violations = [
        "use std::fs;
",
        "std::fs::write(path, secret);
",
        "let f = File::create(p)?;
",
        "OpenOptions::new().append(true);
",
        "println!(\"{secret}\");
",
        "eprintln!(\"x\");
",
        "dbg!(secret);
",
        "log::debug!(\"x\");
",
        "tracing::info!(\"x\");
",
    ];
    for sample in violations {
        assert!(
            !forbidden_credential_tokens(sample).is_empty(),
            "应拦截：{sample}"
        );
    }
    let allowed = [
        "// 不写 std::fs 文件，也不 println!
",
        "let msg = \"File not found\";
",
        "f.debug_struct(\"KeychainCredentialStore\");
",
        "let profile = filesystem_free();
",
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

/// 返回源码（已去注释与字符串内容）中出现 `storage_sqlite` 标识符的行号。
fn storage_sqlite_ident_lines(source: &str) -> Vec<usize> {
    tokens(source)
        .into_iter()
        .filter(|(_, t)| t == "storage_sqlite")
        .map(|(line, _)| line)
        .collect()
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
    assert!(
        offending.is_empty(),
        "src-tauri 业务模块不得直接引用 storage_sqlite（仅 lib.rs 装配存储实例，脱敏改用 security_redact）：{offending:#?}"
    );
}

// --- G-11：审批运行期作用域禁止硬编码内置工具名字面量、常量或 inspect_default_command_keys 补丁 ---

const BUILTIN_TOOL_LITERALS: &[&str] = &[
    "file_read",
    "file_list",
    "file_write",
    "file_edit",
    "terminal_exec",
];

const APPROVAL_WHITELIST_ASSEMBLY_FN: &str = "append_builtin_tool_default_rules";

const APPROVAL_REQUIRED_RUNTIME_SYMBOLS: &[&str] = &[
    "SessionApprovalStore",
    "SessionApprovalHook",
    "validate_always_upgrade",
    "is_eligible_for_session_always",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum ApprovalTokKind {
    Ident(String),
    StrLit(String),
    Punct(char),
}

#[derive(Debug, Clone)]
struct ApprovalTok {
    line: usize,
    kind: ApprovalTokKind,
}

fn try_parse_raw_string_lit(
    chars: &[char],
    start: usize,
    line: &mut usize,
) -> Option<(usize, String)> {
    let mut i = if chars[start] == 'b' {
        start + 2
    } else {
        start + 1
    };
    let mut hashes = 0usize;
    while i < chars.len() && chars[i] == '#' {
        hashes += 1;
        i += 1;
    }
    if chars.get(i) != Some(&'"') {
        return None;
    }
    i += 1;
    let body_start = i;
    while i < chars.len() {
        if chars[i] == '\n' {
            *line += 1;
        }
        if chars[i] == '"' {
            let mut matched = 0usize;
            while matched < hashes && chars.get(i + 1 + matched) == Some(&'#') {
                matched += 1;
            }
            if matched == hashes {
                let body: String = chars[body_start..i].iter().collect();
                return Some((i + 1 + hashes, body));
            }
        }
        i += 1;
    }
    let body: String = chars[body_start..].iter().collect();
    Some((chars.len(), body))
}

fn tokenize_approval_preserving_strings(source: &str) -> Vec<ApprovalTok> {
    let chars: Vec<char> = source.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut block_depth = 0usize;
    let mut out = Vec::new();

    while i < len {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if block_depth > 0 {
            if c == '/' && chars.get(i + 1) == Some(&'*') {
                block_depth += 1;
                i += 2;
            } else if c == '*' && chars.get(i + 1) == Some(&'/') {
                block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            block_depth = 1;
            i += 2;
            continue;
        }
        if (c == 'r' || (c == 'b' && chars.get(i + 1) == Some(&'r')))
            && let Some((next_i, body)) = try_parse_raw_string_lit(&chars, i, &mut line)
        {
            out.push(ApprovalTok {
                line,
                kind: ApprovalTokKind::StrLit(body),
            });
            i = next_i;
            continue;
        }
        if c == '"' || (c == 'b' && chars.get(i + 1) == Some(&'"')) {
            let start_line = line;
            i += if c == 'b' { 2 } else { 1 };
            let mut body = String::new();
            while i < len {
                let ch = chars[i];
                if ch == '\n' {
                    line += 1;
                }
                if ch == '\\' && i + 1 < len {
                    let next = chars[i + 1];
                    if next == '\n' {
                        line += 1;
                    }
                    body.push(next);
                    i += 2;
                    continue;
                }
                i += 1;
                if ch == '"' {
                    break;
                }
                body.push(ch);
            }
            out.push(ApprovalTok {
                line: start_line,
                kind: ApprovalTokKind::StrLit(body),
            });
            continue;
        }
        if c == '\'' {
            let char_lit_len = match (chars.get(i + 1), chars.get(i + 2)) {
                (Some('\\'), _) => chars[i + 2..]
                    .iter()
                    .position(|&ch| ch == '\'' || ch == '\n')
                    .and_then(|p| (chars[i + 2 + p] == '\'').then_some(p + 3)),
                (Some(ch), Some('\'')) if *ch != '\n' => Some(3),
                _ => None,
            };
            if let Some(skip) = char_lit_len {
                i += skip;
                continue;
            }
            out.push(ApprovalTok {
                line,
                kind: ApprovalTokKind::Punct('\''),
            });
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < len && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(ApprovalTok {
                line,
                kind: ApprovalTokKind::Ident(chars[start..i].iter().collect()),
            });
            continue;
        }
        out.push(ApprovalTok {
            line,
            kind: ApprovalTokKind::Punct(c),
        });
        i += 1;
    }

    out
}

fn matching_close_approval(toks: &[ApprovalTok], open: usize) -> usize {
    let (left, right) = match toks[open].kind {
        ApprovalTokKind::Punct('[') => ('[', ']'),
        ApprovalTokKind::Punct('(') => ('(', ')'),
        _ => ('{', '}'),
    };
    let mut depth = 0usize;
    for (idx, tok) in toks.iter().enumerate().skip(open) {
        if tok.kind == ApprovalTokKind::Punct(left) {
            depth += 1;
        } else if tok.kind == ApprovalTokKind::Punct(right) {
            depth -= 1;
            if depth == 0 {
                return idx;
            }
        }
    }
    toks.len()
}

fn strip_cfg_test_items(toks: Vec<ApprovalTok>) -> Vec<ApprovalTok> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < toks.len() {
        let is_cfg_test = toks[i].kind == ApprovalTokKind::Punct('#')
            && toks
                .get(i + 1)
                .is_some_and(|t| t.kind == ApprovalTokKind::Punct('['))
            && toks
                .get(i + 2)
                .is_some_and(|t| t.kind == ApprovalTokKind::Ident("cfg".to_owned()))
            && toks
                .get(i + 3)
                .is_some_and(|t| t.kind == ApprovalTokKind::Punct('('))
            && toks
                .get(i + 4)
                .is_some_and(|t| t.kind == ApprovalTokKind::Ident("test".to_owned()))
            && toks
                .get(i + 5)
                .is_some_and(|t| t.kind == ApprovalTokKind::Punct(')'))
            && toks
                .get(i + 6)
                .is_some_and(|t| t.kind == ApprovalTokKind::Punct(']'));
        if is_cfg_test {
            i += 7;
            while i + 1 < toks.len()
                && toks[i].kind == ApprovalTokKind::Punct('#')
                && toks[i + 1].kind == ApprovalTokKind::Punct('[')
            {
                i = matching_close_approval(&toks, i + 1).saturating_add(1);
            }
            while i < toks.len() {
                if toks[i].kind == ApprovalTokKind::Punct(';') {
                    i += 1;
                    break;
                }
                if toks[i].kind == ApprovalTokKind::Punct('{') {
                    i = matching_close_approval(&toks, i).saturating_add(1);
                    break;
                }
                i += 1;
            }
            continue;
        }
        out.push(toks[i].clone());
        i += 1;
    }
    out
}

struct ApprovalHardcodingScan {
    whitelisted_fn_count: usize,
    seen_runtime_symbols: Vec<String>,
    violations: Vec<(usize, String)>,
}

fn scan_approval_runtime_hardcoding(source: &str) -> ApprovalHardcodingScan {
    let toks = strip_cfg_test_items(tokenize_approval_preserving_strings(source));
    let mut whitelisted_fn_count = 0usize;
    let mut seen_runtime_symbols = Vec::new();
    let mut violations = Vec::new();
    let mut brace_depth = 0usize;
    let mut i = 0usize;

    while i < toks.len() {
        // 仅跳过顶层白名单装配函数 `fn append_builtin_tool_default_rules(...) { ... }`
        if brace_depth == 0
            && toks[i].kind == ApprovalTokKind::Ident("fn".to_owned())
            && toks.get(i + 1).is_some_and(|t| {
                t.kind == ApprovalTokKind::Ident(APPROVAL_WHITELIST_ASSEMBLY_FN.to_owned())
            })
        {
            whitelisted_fn_count += 1;
            i += 2;
            while i < toks.len() && toks[i].kind != ApprovalTokKind::Punct('{') {
                i += 1;
            }
            if i < toks.len() {
                i = matching_close_approval(&toks, i).saturating_add(1);
            }
            continue;
        }

        match &toks[i].kind {
            ApprovalTokKind::Punct('{') => brace_depth += 1,
            ApprovalTokKind::Punct('}') => brace_depth = brace_depth.saturating_sub(1),
            ApprovalTokKind::StrLit(s) if BUILTIN_TOOL_LITERALS.contains(&s.as_str()) => {
                violations.push((toks[i].line, format!("\"{s}\"")));
            }
            ApprovalTokKind::Ident(id) => {
                if APPROVAL_REQUIRED_RUNTIME_SYMBOLS.contains(&id.as_str())
                    && !seen_runtime_symbols.contains(id)
                {
                    seen_runtime_symbols.push(id.clone());
                }
                if id.starts_with("TOOL_FILE_")
                    || id == "TOOL_TERMINAL_EXEC"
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
    let path = src_dir().join("approval.rs");
    let text = std::fs::read_to_string(&path).expect("读取 src-tauri/src/approval.rs 失败");
    let scan = scan_approval_runtime_hardcoding(&text);

    assert_eq!(
        scan.whitelisted_fn_count, 1,
        "approval.rs 必须且仅允许 1 个独立装配白名单函数 `{APPROVAL_WHITELIST_ASSEMBLY_FN}`"
    );
    for required in APPROVAL_REQUIRED_RUNTIME_SYMBOLS {
        assert!(
            scan.seen_runtime_symbols.iter().any(|s| s == required),
            "运行期审批符号 `{required}` 必须出现在非白名单扫描区域内（防测试空转）"
        );
    }
    assert!(
        scan.violations.is_empty(),
        "src-tauri/src/approval.rs 运行期作用域禁止硬编码内置工具名/常量或 inspect_default_command_keys 补丁：{:#?}",
        scan.violations
    );
}

const MAX_TAURI_SPLIT_FILE_LINES: usize = 650;
const MAX_TAURI_SPLIT_FN_LINES: usize = 150;

fn strip_rust_comments_and_strings(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut block_depth = 0usize;

    while i < len {
        if block_depth > 0 {
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                out.push_str("  ");
                i += 2;
            } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                out.push_str("  ");
                i += 2;
            } else if bytes[i] == b'\n' {
                out.push('\n');
                i += 1;
            } else {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            out.push_str("  ");
            i += 2;
            continue;
        }
        if bytes[i] == b'r'
            && (i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
                || (bytes[i - 1] == b'b'
                    && (i == 1 || !(bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'_'))))
        {
            let mut hashes = 0usize;
            let mut j = i + 1;
            while j < len && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < len && bytes[j] == b'"' {
                for _ in i..=j {
                    out.push(' ');
                }
                i = j + 1;
                while i < len {
                    if bytes[i] == b'"'
                        && i + hashes < len
                        && bytes[i + 1..=i + hashes].iter().all(|&b| b == b'#')
                    {
                        for _ in 0..=hashes {
                            out.push(' ');
                        }
                        i += hashes + 1;
                        break;
                    }
                    out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                    i += 1;
                }
                continue;
            }
        }
        if bytes[i] == b'"' {
            out.push(' ');
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    out.push(' ');
                    out.push(if bytes[i + 1] == b'\n' { '\n' } else { ' ' });
                    i += 2;
                } else if bytes[i] == b'"' {
                    out.push(' ');
                    i += 1;
                    break;
                } else {
                    out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] == b'\'' && i + 1 < len {
            if bytes[i + 1] == b'\\' {
                if i + 2 < len && bytes[i + 2] != b'\n' {
                    let mut j = i + 3;
                    while j < len && bytes[j] != b'\'' && bytes[j] != b'\n' {
                        j += 1;
                    }
                    if j < len && bytes[j] == b'\'' {
                        for _ in i..=j {
                            out.push(' ');
                        }
                        i = j + 1;
                        continue;
                    }
                }
            } else if let Some(ch) = src[i + 1..].chars().next() {
                let close_idx = i + 1 + ch.len_utf8();
                if close_idx < len && bytes[close_idx] == b'\'' {
                    for _ in i..=close_idx {
                        out.push(' ');
                    }
                    i = close_idx + 1;
                    continue;
                }
            }
        }
        out.push(if bytes[i].is_ascii() {
            bytes[i] as char
        } else {
            ' '
        });
        i += 1;
    }
    out
}

fn is_cfg_test_attr(attr_body: &str) -> bool {
    let compact: String = attr_body.chars().filter(|c| !c.is_whitespace()).collect();
    compact == "cfg(test)"
}

fn skip_balanced_brackets(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            depth += 1;
        } else if bytes[i] == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// 仅屏蔽紧随 `#[cfg(test)]` 的单个语法项（`use ...;`、`mod tests;`、`mod tests { ... }`、`fn ... { ... }`），
/// 保留同文件后续生产代码不被截断，并返回逐行是否归属 `#[cfg(test)]` 的标记。
fn mask_cfg_test_items(stripped: &str) -> (String, Vec<bool>) {
    let mut bytes = stripped.as_bytes().to_vec();
    let len = bytes.len();
    let mut i = 0usize;
    let mut masked_spans: Vec<(usize, usize)> = Vec::new();

    while i + 1 < len {
        if bytes[i] == b'#' && bytes[i + 1] == b'[' {
            let Some(attr_end) = skip_balanced_brackets(&bytes, i + 1) else {
                break;
            };
            let inner = std::str::from_utf8(&bytes[i + 2..attr_end - 1]).unwrap_or("");
            if is_cfg_test_attr(inner) {
                let item_start = i;
                let mut pos = attr_end;
                loop {
                    while pos < len && bytes[pos].is_ascii_whitespace() {
                        pos += 1;
                    }
                    if pos + 1 < len
                        && bytes[pos] == b'#'
                        && bytes[pos + 1] == b'['
                        && let Some(next_end) = skip_balanced_brackets(&bytes, pos + 1)
                    {
                        pos = next_end;
                        continue;
                    }
                    break;
                }
                let mut paren = 0isize;
                let mut bracket = 0isize;
                let mut brace = 0isize;
                let mut seen_brace = false;
                while pos < len {
                    match bytes[pos] {
                        b'(' => paren += 1,
                        b')' => paren -= 1,
                        b'[' => bracket += 1,
                        b']' => bracket -= 1,
                        b'{' if paren == 0 && bracket == 0 || seen_brace => {
                            brace += 1;
                            seen_brace = true;
                        }
                        b'}' if seen_brace => {
                            brace -= 1;
                            pos += 1;
                            if brace <= 0 {
                                break;
                            }
                            continue;
                        }
                        b';' if !seen_brace && paren == 0 && bracket == 0 => {
                            pos += 1;
                            break;
                        }
                        _ => {}
                    }
                    pos += 1;
                }
                for b in &mut bytes[item_start..pos] {
                    if *b != b'\n' {
                        *b = b' ';
                    }
                }
                masked_spans.push((item_start, pos));
                i = pos;
                continue;
            }
            i = attr_end;
            continue;
        }
        i += 1;
    }

    let masked = String::from_utf8(bytes).expect("ASCII 剥离源码应为合法 UTF-8");
    let masked_lines: Vec<&str> = masked.lines().collect();
    let mut cfg_test_line_flags = vec![false; masked_lines.len()];
    let mut line_starts = Vec::with_capacity(masked_lines.len());
    let mut offset = 0usize;
    for seg in masked.split_inclusive('\n') {
        line_starts.push((offset, offset + seg.len()));
        offset += seg.len();
    }
    for (ln, (ls, le)) in line_starts.iter().enumerate() {
        if ln < cfg_test_line_flags.len()
            && masked_lines[ln].trim().is_empty()
            && masked_spans.iter().any(|(s, e)| *s < *le && *e > *ls)
        {
            cfg_test_line_flags[ln] = true;
        }
    }
    (masked, cfg_test_line_flags)
}

fn strip_leading_attrs(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim_start();
        let Some(after_hash) = trimmed.strip_prefix("#[") else {
            return trimmed;
        };
        let mut depth = 1usize;
        let mut end = None;
        for (idx, ch) in after_hash.char_indices() {
            if ch == '[' {
                depth += 1;
            } else if ch == ']' {
                depth -= 1;
                if depth == 0 {
                    end = Some(idx + 1);
                    break;
                }
            }
        }
        let Some(end_idx) = end else {
            return trimmed;
        };
        s = &after_hash[end_idx..];
    }
}

fn fn_name_on_line(trimmed: &str) -> Option<&str> {
    let mut rest = strip_leading_attrs(trimmed);
    if let Some(after_pub) = rest.strip_prefix("pub") {
        let after_pub = after_pub.trim_start();
        if let Some(after_paren) = after_pub.strip_prefix('(') {
            let (_, tail) = after_paren.split_once(')')?;
            rest = tail.trim_start();
        } else if rest.starts_with("pub ") || rest.starts_with("pub\t") {
            rest = after_pub;
        }
    }
    loop {
        let mut advanced = false;
        for kw in ["default ", "const ", "async ", "unsafe ", "extern "] {
            if let Some(tail) = rest.strip_prefix(kw) {
                rest = tail.trim_start();
                advanced = true;
            }
        }
        if !advanced {
            break;
        }
    }
    let after_fn = rest.strip_prefix("fn ")?.trim_start();
    let end = after_fn
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(after_fn.len());
    (end > 0).then_some(&after_fn[..end])
}

fn check_size_budget(label: &str, src: &str) -> Vec<String> {
    let stripped = strip_rust_comments_and_strings(src);
    let (masked, cfg_test_flags) = mask_cfg_test_items(&stripped);
    let raw_lines: Vec<&str> = src.lines().collect();
    let code_lines: Vec<&str> = masked.lines().collect();
    let cfg_test_lines = cfg_test_flags.iter().filter(|&&flag| flag).count();
    let prod_lines = raw_lines.len().saturating_sub(cfg_test_lines);
    let mut violations = Vec::new();
    if prod_lines > MAX_TAURI_SPLIT_FILE_LINES {
        violations.push(format!(
            "{label}: 生产有效行数 {prod_lines} 超出上限 {MAX_TAURI_SPLIT_FILE_LINES}"
        ));
    }

    let mut i = 0usize;
    while i < code_lines.len() {
        let trimmed = code_lines[i].trim_start();
        if let Some(name) = fn_name_on_line(trimmed) {
            let start = i;
            let mut paren = 0isize;
            let mut bracket = 0isize;
            let mut brace = 0isize;
            let mut started = false;
            let mut aborted_decl = false;
            let mut j = i;
            while j < code_lines.len() {
                for ch in code_lines[j].chars() {
                    if !started {
                        match ch {
                            '(' => paren += 1,
                            ')' => paren -= 1,
                            '[' => bracket += 1,
                            ']' => bracket -= 1,
                            '{' if paren == 0 && bracket == 0 => {
                                brace = 1;
                                started = true;
                            }
                            ';' if paren == 0 && bracket == 0 => {
                                aborted_decl = true;
                                break;
                            }
                            _ => {}
                        }
                    } else if ch == '{' {
                        brace += 1;
                    } else if ch == '}' {
                        brace -= 1;
                        if brace <= 0 {
                            break;
                        }
                    }
                }
                if aborted_decl || (started && brace <= 0) {
                    break;
                }
                j += 1;
            }
            if started {
                let len = j - start + 1;
                if len > MAX_TAURI_SPLIT_FN_LINES {
                    violations.push(format!(
                        "{label}:{} fn {name} 共 {len} 行，超出上限 {MAX_TAURI_SPLIT_FN_LINES}",
                        start + 1
                    ));
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    violations
}

#[test]
fn runtime_and_dto_split_size_budget() {
    // 负向样例自检（ADR-0003）：覆盖超限文件、前置 #[cfg(test)] 项后超限生产代码、签名数组分号、同行属性与转义单引号。
    let big_file = format!(
        "#[cfg(test)]\nmod tests;\n{}",
        "fn ok() {}\n".repeat(MAX_TAURI_SPLIT_FILE_LINES + 1)
    );
    assert!(
        !check_size_budget("synthetic_big_file.rs", &big_file).is_empty(),
        "负向样例：前置 #[cfg(test)] 声明后超 650 行生产文件必须被拦住"
    );
    let after_cfg_test_fn = format!(
        "#[cfg(test)]\nuse std::sync::Weak;\npub async fn oversized_after_cfg() {{\n{}}}\n",
        "    let _x = 1;\n".repeat(MAX_TAURI_SPLIT_FN_LINES)
    );
    assert!(
        !check_size_budget("synthetic_after_cfg_test.rs", &after_cfg_test_fn).is_empty(),
        "负向样例：#[cfg(test)] use 之后的超 150 行生产函数必须被拦住"
    );
    let array_sig_fn = format!(
        "pub fn oversized_array_sig(buf: [u8; 32]) -> [u8; 16] {{\n{}    [0; 16]\n}}\n",
        "    let _x = buf[0];\n".repeat(MAX_TAURI_SPLIT_FN_LINES)
    );
    assert!(
        !check_size_budget("synthetic_array_sig.rs", &array_sig_fn).is_empty(),
        "负向样例：签名含 [u8; 32] 分号的超 150 行函数必须被拦住"
    );
    let inline_attr_fn = format!(
        "#[inline] pub fn oversized_inline() {{\n{}}}\n",
        "    let _x = 1;\n".repeat(MAX_TAURI_SPLIT_FN_LINES)
    );
    assert!(
        !check_size_budget("synthetic_inline_attr.rs", &inline_attr_fn).is_empty(),
        "负向样例：同行 #[inline] 属性修饰的超 150 行函数必须被拦住"
    );
    let escaped_quote_fn = format!(
        "fn oversized_escaped_quote() {{\n    let _chars = ['\\'','\"'];\n{}}}\n",
        "    let _x = 1;\n".repeat(MAX_TAURI_SPLIT_FN_LINES)
    );
    assert!(
        !check_size_budget("synthetic_escaped_quote.rs", &escaped_quote_fn).is_empty(),
        "负向样例：含紧凑转义单引号 ['\\'','\"'] 的超 150 行函数必须被拦住"
    );
    let cfg_test_inline_mod = format!(
        "fn small_prod() {{}}\n#[cfg(test)]\nmod tests {{\n    fn huge_test() {{\n{}    }}\n}}\n",
        "        let _x = 1;\n".repeat(MAX_TAURI_SPLIT_FN_LINES + 50)
    );
    assert!(
        check_size_budget("synthetic_cfg_test_only.rs", &cfg_test_inline_mod).is_empty(),
        "正向样例：#[cfg(test)] 块内超长测试函数不应误报"
    );

    let mut violations = Vec::new();
    for subdir in ["runtime", "dto"] {
        let dir = src_dir().join(subdir);
        assert!(
            dir.is_dir(),
            "T-048 应将 src-tauri/src/{subdir}.rs 拆分为 src-tauri/src/{subdir}/ 子模块目录"
        );
        let files = rust_files(&dir);
        assert!(
            !files.is_empty(),
            "src-tauri/src/{subdir}/ 下应存在拆分子模块"
        );
        for file in &files {
            if file.file_name().and_then(|s| s.to_str()) == Some("tests.rs") {
                continue;
            }
            let src = std::fs::read_to_string(file).expect("读取源码失败");
            let label = file
                .strip_prefix(src_dir())
                .unwrap_or(file)
                .display()
                .to_string();
            violations.extend(check_size_budget(&label, &src));
        }
    }
    assert!(
        violations.is_empty(),
        "src-tauri runtime/dto 体量核验失败:\n{}",
        violations.join("\n")
    );
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn contains_struct_literal(masked: &str, type_name: &str) -> bool {
    let bytes = masked.as_bytes();
    let needle = type_name.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = masked[start..].find(type_name) {
        let idx = start + rel;
        let left_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
        let after = idx + needle.len();
        let right_boundary = after >= bytes.len() || !is_ident_byte(bytes[after]);
        if left_ok && right_boundary {
            let mut cursor = after;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'{' {
                return true;
            }
        }
        start = after;
    }
    false
}

fn contains_builder_call(masked: &str, method_name: &str) -> bool {
    let bytes = masked.as_bytes();
    let needle = method_name.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = masked[start..].find(method_name) {
        let idx = start + rel;
        let after = idx + needle.len();
        let right_boundary = after >= bytes.len() || !is_ident_byte(bytes[after]);
        if right_boundary {
            let mut left = idx;
            while left > 0 && bytes[left - 1].is_ascii_whitespace() {
                left -= 1;
            }
            let has_call_prefix = (left > 0 && bytes[left - 1] == b'.')
                || (left >= 2 && bytes[left - 2] == b':' && bytes[left - 1] == b':');
            let mut right = after;
            while right < bytes.len() && bytes[right].is_ascii_whitespace() {
                right += 1;
            }
            if has_call_prefix && right < bytes.len() && bytes[right] == b'(' {
                return true;
            }
        }
        start = after;
    }
    false
}

fn check_adapter_config_builder_guard(sources: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    let masked_files: Vec<(String, String)> = sources
        .iter()
        .map(|(label, src)| {
            let normalized = label.replace('\\', "/");
            let stripped = strip_rust_comments_and_strings(src);
            let (masked, _) = mask_cfg_test_items(&stripped);
            (normalized, masked)
        })
        .collect();

    let mut declared_builders = Vec::new();
    let mut violations = Vec::new();

    for (label, masked) in &masked_files {
        if label == "provider_presets.rs" || label == "provider_config.rs" {
            for line in masked.lines() {
                if let Some(name) = fn_name_on_line(line.trim_start())
                    && name.starts_with("to_")
                    && name.ends_with("_config")
                {
                    declared_builders.push((label.clone(), name.to_owned()));
                }
            }
        }

        if label.starts_with("runtime/") {
            for forbidden in [
                "AnthropicConfig",
                "OpenAiChatConfig",
                "OpenAiResponsesConfig",
            ] {
                if contains_struct_literal(masked, forbidden) {
                    violations.push(format!(
                        "{label}: 禁止在 runtime/ 中直接构造 `{forbidden} {{ ... }}` 字面量，请统一调用 ResolvedConnection::to_*_config"
                    ));
                }
            }
        }
    }

    for (decl_file, builder_name) in &declared_builders {
        let called_in_prod = masked_files
            .iter()
            .any(|(_, masked)| contains_builder_call(masked, builder_name));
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

    // 真实仓库全量生产源码扫描。
    let base = src_dir();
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
            let src = std::fs::read_to_string(path).expect("读取 src-tauri 源码失败");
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
