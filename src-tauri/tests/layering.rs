//! 桌面壳内部分层的结构测试：`commands` 是唯一的 IPC 入口层。
//!
//! 约束（见 docs/architecture/overview.md 分层规则）：
//! - `#[tauri::command]` 只能写在 `src/commands.rs` 或 `src/commands/` 下，IPC 入口不散落到组装层；
//! - `commands` 模块在 crate 内私有（`mod commands;`），对外只通过 lib.rs 的显式 `pub use`
//!   暴露需要的项，避免新增的入口函数自动变成公开 API。
//!
//! 每条检查先用故意违规的样例证明拦得住，再对真实源码断言干净。

use std::path::{Path, PathBuf};

const COMMANDS_HINT: &str = "IPC 入口只能放在 src-tauri/src/commands.rs 或 src-tauri/src/commands/ 下：\
     把这个 #[tauri::command] 函数移进 commands 模块，组装层只负责注册 handler";

const VISIBILITY_HINT: &str = "commands 模块必须在 lib.rs 里私有声明为 `mod commands;`：\
     需要给测试或其他 crate 用的项，在 lib.rs 里逐个 `pub use commands::xxx`";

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

/// 返回源码中声明 tauri command 的行号（跳过注释行）。
fn command_attribute_lines(source: &str) -> Vec<usize> {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            let code: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            !code.starts_with("//")
                && (code.starts_with("#[tauri::command") || code.starts_with("#[command"))
        })
        .map(|(index, _)| index + 1)
        .collect()
}

/// lib.rs 里 commands 模块的声明是否公开（`pub mod commands`、`pub(crate) mod commands` 等）。
/// `pub(crate)` 也算：它让 crate 内任何地方都能绕过 lib.rs 的显式导出。
fn commands_declared_public(lib_source: &str) -> bool {
    lib_source.lines().any(|line| {
        let code = line.trim_start();
        !code.starts_with("//") && code.starts_with("pub") && code.contains("mod commands")
    })
}

fn commands_declared_private(lib_source: &str) -> bool {
    lib_source
        .lines()
        .any(|line| line.trim() == "mod commands;" || line.trim() == "mod commands {")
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
}
