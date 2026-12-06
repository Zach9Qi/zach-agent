//! `provider-common` 分层与反复制结构测试（ADR-0003、ADR-0020 `G-01` / `G-08`）。
//!
//! 约束：
//! 1. `G-01` 依赖矩阵：`provider-common` 全部生产依赖（含 `[target.*.dependencies]`、`package = "..."` 改名与 `-`/`_` 归一化）
//!    及传递闭包不得引入上层协议适配器、存储、审批、工具、钥匙串或桌面壳；
//!    `src-tauri` 生产依赖须包含 `provider-common` 以复用 `MAX_MODEL_ID_CHARS`；
//! 2. `G-08` 唯一真相源：所有 `crates/provider-*`（除 `provider-common`）的生产 `[dependencies]` 必含 `provider-common`，
//!    且 `src/` 去注释生产源码中不得重定义公共传输/重试/脱敏函数。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

const FORBIDDEN_PROVIDER_COMMON_DEPS: &[&str] = &[
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "storage-sqlite",
    "approval-policy",
    "tool-fs",
    "tool-terminal",
    "context-budget",
    "workspace-sandbox",
    "command-guard",
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "rusqlite",
    "libsqlite3-sys",
    "keyring",
];

const FORBIDDEN_SHARED_PROVIDER_FNS: &[&str] = &[
    "is_retryable_status",
    "parse_retry_after",
    "backoff_delay",
    "read_bounded_body",
    "read_error_body",
    "read_error_body_with_deadline",
    "cancellable_sleep",
    "cancellable_sleep_until",
    "normalize_model_id",
    "map_http_error",
    "map_transport_error",
    "redact_message",
    "redact_tokens",
    "redact_sk_tokens",
    "redact_prefixed_secret",
    "spawn_sse_stream",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn normalize_crate_name(name: &str) -> String {
    name.replace('_', "-")
}

fn collect_dep_table(table: &Table, out: &mut Vec<String>) {
    for (alias, spec) in table {
        let actual = spec
            .as_table()
            .and_then(|t| t.get("package"))
            .and_then(Value::as_str)
            .unwrap_or(alias.as_str());
        out.push(normalize_crate_name(actual));
    }
}

/// 解析单个 `Cargo.toml` 的全部生产依赖（采集 `[dependencies]` 与 `[target.*.dependencies]`，
/// 解析 `package = "..."` 改名并归一化 `-`/`_`，排除 `[dev-dependencies]` 与 `[build-dependencies]`）。
fn parse_prod_deps(manifest_source: &str) -> Vec<String> {
    let table: Table = toml::from_str(manifest_source).expect("解析 Cargo.toml 失败");
    let mut deps = Vec::new();
    if let Some(normal) = table.get("dependencies").and_then(Value::as_table) {
        collect_dep_table(normal, &mut deps);
    }
    if let Some(targets) = table.get("target").and_then(Value::as_table) {
        for target_cfg in targets.values().filter_map(Value::as_table) {
            if let Some(normal) = target_cfg.get("dependencies").and_then(Value::as_table) {
                collect_dep_table(normal, &mut deps);
            }
        }
    }
    deps.sort();
    deps.dedup();
    deps
}

fn load_workspace_prod_manifests(root: &Path) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        let manifest = dir.join("Cargo.toml");
        if manifest.is_file() {
            let text = std::fs::read_to_string(&manifest).expect("读取 Cargo.toml 失败");
            let parsed: Table = toml::from_str(&text).expect("解析 Cargo.toml 失败");
            let name = normalize_crate_name(
                parsed["package"]["name"]
                    .as_str()
                    .expect("缺少 package.name"),
            );
            map.insert(name, parse_prod_deps(&text));
        }
    }
    let tauri_manifest = root.join("src-tauri/Cargo.toml");
    if tauri_manifest.is_file() {
        let text =
            std::fs::read_to_string(&tauri_manifest).expect("读取 src-tauri/Cargo.toml 失败");
        let parsed: Table = toml::from_str(&text).expect("解析 Cargo.toml 失败");
        let name = normalize_crate_name(
            parsed["package"]["name"]
                .as_str()
                .expect("缺少 package.name"),
        );
        map.insert(name, parse_prod_deps(&text));
    }
    map
}

fn forbidden_in_prod_closure(
    manifests: &HashMap<String, Vec<String>>,
    root: &str,
    forbidden: &[&str],
) -> Vec<String> {
    let root_norm = normalize_crate_name(root);
    let mut offending = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![(root_norm.clone(), root_norm.clone())];
    while let Some((pkg, chain)) = stack.pop() {
        if !seen.insert(pkg.clone()) {
            continue;
        }
        if pkg != root_norm
            && forbidden
                .iter()
                .any(|&ban| pkg == ban || pkg.starts_with(&format!("{ban}-")))
        {
            offending.push(chain);
            continue;
        }
        if let Some(deps) = manifests.get(&pkg) {
            for dep in deps {
                stack.push((dep.clone(), format!("{chain} -> {dep}")));
            }
        }
    }
    offending.sort();
    offending
}

/// 校验非 `provider-common` 的协议适配器清单是否直接声明了 `provider-common` 生产依赖。
fn missing_provider_common_dep(manifests: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut missing = Vec::new();
    for (name, deps) in manifests {
        if name.starts_with("provider-")
            && name != "provider-common"
            && !deps.iter().any(|d| d == "provider-common")
        {
            missing.push(name.clone());
        }
    }
    missing.sort();
    missing
}

/// 去掉单行 `//` 注释，并把字符串与字符字面量内容替换为空格，避免 `'"'`/`'\"'` 触发误吞。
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

fn tokenize_all(source: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let chars: Vec<char> = code_only(line).chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c.is_whitespace() {
                i += 1;
            } else if c.is_alphanumeric() || c == '_' {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                out.push((idx + 1, chars[start..i].iter().collect()));
            } else {
                out.push((idx + 1, c.to_string()));
                i += 1;
            }
        }
    }
    out
}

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

/// 提取生产代码 token 流：精确跳过被 `#[cfg(test)]` 修饰的单个语句或块。
fn tokenize_prod_source(source: &str) -> Vec<(usize, String)> {
    let toks = tokenize_all(source);
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if toks[i].1 == "#"
            && toks.get(i + 1).is_some_and(|(_, t)| t == "[")
            && toks.get(i + 2).is_some_and(|(_, t)| t == "cfg")
            && toks.get(i + 3).is_some_and(|(_, t)| t == "(")
            && toks.get(i + 4).is_some_and(|(_, t)| t == "test")
            && toks.get(i + 5).is_some_and(|(_, t)| t == ")")
            && toks.get(i + 6).is_some_and(|(_, t)| t == "]")
        {
            i += 7;
            while i + 1 < toks.len() && toks[i].1 == "#" && toks[i + 1].1 == "[" {
                i = matching_close(&toks, i + 1).saturating_add(1);
            }
            while i < toks.len() {
                if toks[i].1 == ";" {
                    i += 1;
                    break;
                }
                if toks[i].1 == "{" {
                    i = matching_close(&toks, i).saturating_add(1);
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

fn find_redefined_shared_fns(source: &str) -> Vec<(usize, String)> {
    let toks = tokenize_prod_source(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if toks[i].1 == "fn" && FORBIDDEN_SHARED_PROVIDER_FNS.contains(&toks[i + 1].1.as_str()) {
            hits.push((toks[i].0, toks[i + 1].1.clone()));
        }
    }
    hits
}

fn find_redefined_max_model_id_const(source: &str) -> Vec<usize> {
    let toks = tokenize_prod_source(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if toks[i].1 == "const" && toks[i + 1].1 == "MAX_MODEL_ID_CHARS" {
            hits.push(toks[i].0);
        }
    }
    hits
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if !dir.is_dir() {
        return files;
    }
    for entry in std::fs::read_dir(dir).expect("读取目录失败") {
        let path = entry.expect("读取目录项失败").path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}

#[test]
fn g08_and_g01_detectors_reject_violations_and_accept_clean_samples() {
    // 1. 负向样例：provider 缺失 provider-common 生产依赖（仅放 dev-dependencies 仍必须失败）
    let mut manifests = HashMap::new();
    manifests.insert(
        "provider-demo".to_owned(),
        parse_prod_deps(
            r#"
[package]
name = "provider-demo"
[dependencies]
agent-core = { path = "../agent-core" }
[dev-dependencies]
provider-common = { path = "../provider-common" }
"#,
        ),
    );
    assert_eq!(
        missing_provider_common_dep(&manifests),
        vec!["provider-demo".to_owned()],
        "缺失 provider-common 生产依赖必须被 G-08 拦截"
    );

    // 正向样例：生产依赖通过下划线或重命名引入 provider-common 均应通过
    manifests.insert(
        "provider-demo".to_owned(),
        parse_prod_deps(
            r#"
[package]
name = "provider-demo"
[dependencies]
common = { package = "provider_common", path = "../provider-common" }
"#,
        ),
    );
    assert!(missing_provider_common_dep(&manifests).is_empty());

    // 2. 负向样例：provider-common 反向引入上层 crate / DB / Tauri
    for (label, manifest) in [
        (
            "direct provider",
            r#"
[package]
name = "provider-common"
[dependencies]
provider-anthropic = { path = "../provider-anthropic" }
"#,
        ),
        (
            "target sqlite",
            r#"
[package]
name = "provider-common"
[target.'cfg(unix)'.dependencies]
storage-sqlite = { path = "../storage-sqlite" }
"#,
        ),
        (
            "renamed keyring",
            r#"
[package]
name = "provider-common"
[dependencies]
vault = { package = "keyring", version = "3" }
"#,
        ),
    ] {
        manifests.insert("provider-common".to_owned(), parse_prod_deps(manifest));
        assert!(
            !forbidden_in_prod_closure(
                &manifests,
                "provider-common",
                FORBIDDEN_PROVIDER_COMMON_DEPS
            )
            .is_empty(),
            "{label} 违规依赖必须被 G-01 拦截"
        );
    }

    // 3. 负向样例：在去注释生产源码中重定义公共传输/重试/脱敏函数（含 char 字面量与 #[cfg(test)] 后恢复扫描）
    let bad_source = "\
let q = '\"'; fn is_retryable_status(status: u16) -> bool { status == 429 }
#[cfg(test)]
use std::time::Duration;
fn parse_retry_after() {}
#[cfg(test)]
mod unit { fn backoff_delay() {} }
pub fn normalize_model_id(raw: &str) -> Option<String> { None }
fn redact_tokens(s: &str) -> String { s.into() }
";
    assert_eq!(
        find_redefined_shared_fns(bad_source),
        vec![
            (1, "is_retryable_status".to_owned()),
            (4, "parse_retry_after".to_owned()),
            (7, "normalize_model_id".to_owned()),
            (8, "redact_tokens".to_owned()),
        ]
    );

    // 正向样例：注释、字符串、`pub use` 重导出与 `#[cfg(test)]` 块内均不误报
    let clean_source = "\
// fn is_retryable_status 不应命中注释
let doc = \"fn parse_retry_after() {}\";
pub use provider_common::{MAX_MODEL_ID_CHARS, normalize_model_id};
#[cfg(test)]
mod tests {
    fn is_retryable_status() {}
}
";
    assert!(find_redefined_shared_fns(clean_source).is_empty());

    assert_eq!(
        find_redefined_max_model_id_const("pub const MAX_MODEL_ID_CHARS: usize = 128;\n"),
        vec![1]
    );
    assert!(
        find_redefined_max_model_id_const("pub use provider_common::MAX_MODEL_ID_CHARS;\n")
            .is_empty()
    );
}

#[test]
fn provider_common_and_tauri_dependency_matrix_is_clean() {
    let manifests = load_workspace_prod_manifests(&workspace_root());
    assert!(
        manifests.contains_key("provider-common"),
        "工作区清单必须包含 provider-common"
    );
    assert!(
        manifests.contains_key("zach-agent"),
        "工作区清单必须包含 src-tauri/Cargo.toml（zach-agent）"
    );

    let forbidden_hits = forbidden_in_prod_closure(
        &manifests,
        "provider-common",
        FORBIDDEN_PROVIDER_COMMON_DEPS,
    );
    assert!(
        forbidden_hits.is_empty(),
        "provider-common 生产依赖不得引入上层协议/存储/审批/桌面壳：{forbidden_hits:#?}"
    );

    // G-01 白名单矩阵：src-tauri 显式依赖 provider-common 以复用 MAX_MODEL_ID_CHARS
    let tauri_deps = &manifests["zach-agent"];
    assert!(
        tauri_deps.iter().any(|d| d == "provider-common"),
        "src-tauri/Cargo.toml 生产依赖必须包含 provider-common（用于复用 MAX_MODEL_ID_CHARS）"
    );
}

#[test]
fn all_provider_crates_depend_on_provider_common_and_do_not_redefine_shared_helpers() {
    let root = workspace_root();
    let manifests = load_workspace_prod_manifests(&root);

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

    let mut offending = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !name.starts_with("provider-") || name == "provider-common" {
            continue;
        }
        for file in rust_files(&dir.join("src")) {
            let source = std::fs::read_to_string(&file).expect("读取源码失败");
            for (line, func) in find_redefined_shared_fns(&source) {
                offending.push(format!("{}:{line}: fn {func}", file.display()));
            }
        }
    }
    assert!(
        offending.is_empty(),
        "provider-* 生产源码不得重定义已下沉至 provider-common 的公共传输/重试/脱敏函数（G-08）：{offending:#?}"
    );

    // 额外校验：MAX_MODEL_ID_CHARS 只能定义在 provider-common，三协议与 src-tauri 均须复用导出。
    let mut dup_consts = Vec::new();
    let mut const_scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if name.starts_with("provider-") && name != "provider-common" {
            const_scan_dirs.push(dir.join("src"));
        }
    }
    for dir in const_scan_dirs {
        for file in rust_files(&dir) {
            let source = std::fs::read_to_string(&file).expect("读取源码失败");
            for line in find_redefined_max_model_id_const(&source) {
                dup_consts.push(format!(
                    "{}:{line}: const MAX_MODEL_ID_CHARS",
                    file.display()
                ));
            }
        }
    }
    assert!(
        dup_consts.is_empty(),
        "MAX_MODEL_ID_CHARS 唯一真相源为 crates/provider-common，发现重复定义：{dup_consts:#?}"
    );
}
