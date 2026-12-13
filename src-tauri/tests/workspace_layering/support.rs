use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use toml::{Table, Value};

use crate::common::rust_lexer::{TokKind, matching_close, prod_tokens};

pub(super) const FORBIDDEN_BASE_CRATE_DEPS: &[&str] = &[
    "agent-core",
    "runtime-dto",
    "runtime-config",
    "agent-runtime",
    "approval-policy",
    "storage-sqlite",
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "tokio",
    "async-std",
    "smol",
    "reqwest",
    "hyper",
    "rusqlite",
    "libsqlite3-sys",
    "keyring",
];

pub(super) const FORBIDDEN_PROVIDER_COMMON_DEPS: &[&str] = &[
    "runtime-dto",
    "runtime-config",
    "agent-runtime",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "storage-sqlite",
    "approval-policy",
    "tool-fs",
    "tool-terminal",
    "context-manager",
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

/// 与 `crates/agent-core/tests/common/mod.rs` 对齐的全量桌面壳/异步运行时/HTTP/TLS/数据库/钥匙串禁用集合。
pub(super) const FORBIDDEN_SYNC_NO_IO_DEPS: &[&str] = &[
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "tokio",
    "async-std",
    "smol",
    "async-io",
    "mio",
    "reqwest",
    "hyper",
    "ureq",
    "surf",
    "isahc",
    "awc",
    "h2",
    "rustls",
    "native-tls",
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
    "sqlx",
    "diesel",
    "sea-orm",
    "sled",
    "rocksdb",
    "keyring",
];

/// `crates/runtime-dto/Cargo.toml` 严格允许的默认生产依赖白名单（按归一化名升序排列）。
pub(super) const ALLOWED_RUNTIME_DTO_PROD_DEPS: &[&str] =
    &["agent-core", "security-redact", "serde", "serde-json"];

/// `crates/runtime-dto/Cargo.toml` 严格允许的非默认 `optional = true` 依赖白名单（ADR-0029 第 3 节）。
pub(super) const ALLOWED_RUNTIME_DTO_OPTIONAL_DEPS: &[&str] = &["ts-rs"];

/// `crates/runtime-config/Cargo.toml` 严格允许的生产依赖白名单（按归一化名升序排列）。
pub(super) const ALLOWED_RUNTIME_CONFIG_PROD_DEPS: &[&str] = &[
    "agent-core",
    "command-guard",
    "runtime-dto",
    "serde",
    "serde-json",
    "url",
    "workspace-sandbox",
];

const FORBIDDEN_RUNTIME_DTO_EXTRA_DEPS: &[&str] = &[
    "runtime-config",
    "agent-runtime",
    "approval-policy",
    "command-guard",
    "workspace-sandbox",
    "terminal-pty",
    "provider-common",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "tool-fs",
    "tool-terminal",
    "context-manager",
    "url",
    "ts-rs",
];

const FORBIDDEN_RUNTIME_CONFIG_EXTRA_DEPS: &[&str] = &[
    "agent-runtime",
    "approval-policy",
    "terminal-pty",
    "provider-common",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "tool-fs",
    "tool-terminal",
    "context-manager",
];

pub(super) static FORBIDDEN_RUNTIME_DTO_DEPS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    FORBIDDEN_SYNC_NO_IO_DEPS
        .iter()
        .chain(FORBIDDEN_RUNTIME_DTO_EXTRA_DEPS.iter())
        .copied()
        .collect()
});

pub(super) static FORBIDDEN_RUNTIME_CONFIG_DEPS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| {
        FORBIDDEN_SYNC_NO_IO_DEPS
            .iter()
            .chain(FORBIDDEN_RUNTIME_CONFIG_EXTRA_DEPS.iter())
            .copied()
            .collect()
    });

/// 严格校验实际生产依赖集合与白名单完全一致，返回 `(多出的未授权依赖, 缺失的白名单依赖)`。
pub(super) fn prod_dep_whitelist_diff(
    actual: &[String],
    allowed: &[&str],
) -> (Vec<String>, Vec<String>) {
    let allowed_set: BTreeSet<String> = allowed.iter().map(|s| normalize_crate_name(s)).collect();
    let actual_set: BTreeSet<String> = actual.iter().map(|s| normalize_crate_name(s)).collect();
    let unexpected = actual_set.difference(&allowed_set).cloned().collect();
    let missing = allowed_set.difference(&actual_set).cloned().collect();
    (unexpected, missing)
}

pub(super) const FORBIDDEN_AGENT_RUNTIME_DEPS: &[&str] = &[
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "keyring",
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
];

pub(super) const FORBIDDEN_APPROVAL_POLICY_DEPS: &[&str] = &[
    "tool-fs",
    "tool-terminal",
    "runtime-dto",
    "runtime-config",
    "agent-runtime",
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "keyring",
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
];

pub(super) const FORBIDDEN_CONTEXT_MANAGER_DEPS: &[&str] = &[
    "runtime-dto",
    "runtime-config",
    "agent-runtime",
    "approval-policy",
    "storage-sqlite",
    "provider-anthropic",
    "provider-openai-chat",
    "provider-openai-responses",
    "provider-common",
    "tool-fs",
    "tool-terminal",
    "zach-agent",
    "tauri",
    "wry",
    "tao",
    "tokio",
    "async-std",
    "smol",
    "reqwest",
    "hyper",
    "rusqlite",
    "libsqlite3-sys",
    "keyring",
];

pub(super) const FORBIDDEN_TERMINAL_PTY_DEPS: &[&str] = &[
    "approval-policy",
    "tool-fs",
    "tool-terminal",
    "tauri",
    "wry",
    "tao",
    "zach-agent",
    "storage-sqlite",
    "rusqlite",
    "libsqlite3-sys",
    "keyring",
    "runtime-dto",
    "runtime-config",
    "agent-runtime",
    "reqwest",
    "hyper",
];

pub(super) const FORBIDDEN_SCANNER_FNS: &[&str] = &[
    "redact_sk_tokens",
    "redact_prefixed_secret",
    "redact_sensitive_text",
    "is_secret_token_char",
];

pub(super) const FORBIDDEN_PATH_HELPER_FNS: &[&str] = &[
    "strip_display_path",
    "matches_inside_path_pattern",
    "matches_outside_path_pattern",
    "is_windows_drive_absolute",
    "snapshot_path_key",
    "workspace_roots_equivalent",
    "paths_equivalent",
];

pub(super) const FORBIDDEN_SHARED_PROVIDER_FNS: &[&str] = &[
    "is_retryable_status",
    "parse_retry_after",
    "backoff_delay",
    "read_bounded_body",
    "read_error_body",
    "read_error_body_with_deadline",
    "cancellable_sleep",
    "cancellable_sleep_until",
    "map_http_error",
    "map_transport_error",
    "redact_message",
    "redact_tokens",
    "redact_sk_tokens",
    "redact_prefixed_secret",
    "spawn_sse_stream",
    "validate_request_basics",
    "encode_image_url",
    "normalize_tool_use_input_value",
    "serialize_tool_use_arguments",
    "render_tool_result_text",
    "deserialize_null_default",
    "is_retryable_error_code",
    "is_retryable_error_type",
    "parse_openai_models_response",
    "parse_sse_json_frame",
    "parse_sse_error",
    "build_bearer_headers",
    "prepare_authenticated_headers",
    "open_json_sse_stream",
    "fetch_openai_models",
];

const BUILTIN_TOOL_LITERALS: &[&str] =
    &["read", "write", "edit", "grep", "find", "exec", "terminals"];

pub(super) const DUPLICATE_LEXER_FNS: &[&str] = &[
    "code_only",
    "tokenize",
    "tokenize_source",
    "tokenize_approval_preserving_strings",
    "prod_tokens",
    "code_tokens",
    "strip_cfg_test_items",
    "strip_rust_comments_and_strings",
    "strip_comments_and_literals",
    "try_raw_string_open",
    "try_parse_raw_string",
    "skip_quoted_string",
];

pub(super) fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

pub(super) fn normalize_crate_name(name: &str) -> String {
    name.replace('_', "-")
}

/// 根 `Cargo.toml` `[workspace.dependencies]` 中的可继承依赖模板。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkspaceDepSpec {
    pub pkg: String,
    pub default_features: bool,
    pub features: Vec<String>,
}

/// 单条生产依赖条目（含别名、真实归一化 crate 名、`optional` 与默认传递的 feature 列表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DepSpec {
    pub alias: String,
    pub pkg: String,
    pub optional: bool,
    pub default_features: bool,
    pub features: Vec<String>,
}

/// 单个 `Cargo.toml` 解析后的生产依赖与 `[features]` 定义。
#[derive(Debug, Clone, Default)]
pub(super) struct WorkspaceManifest {
    pub deps: Vec<DepSpec>,
    pub features: HashMap<String, Vec<String>>,
}

/// 单个 `Cargo.toml` 解析后的生产依赖分区结果：严格区分默认激活依赖与 `optional = true` 非默认依赖。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ParsedProdDeps {
    pub default_active: Vec<String>,
    pub optional_inactive: Vec<String>,
}

fn extract_str_array(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn read_default_features_flag(tbl: Option<&Table>) -> Option<bool> {
    tbl.and_then(|t| {
        t.get("default-features")
            .or_else(|| t.get("default_features"))
    })
    .and_then(Value::as_bool)
}

/// 解析根 `Cargo.toml` 的 `[workspace.dependencies]`，供成员 `workspace = true` 依赖继承。
pub(super) fn parse_workspace_deps(
    root_manifest_source: &str,
) -> HashMap<String, WorkspaceDepSpec> {
    let table: Table = toml::from_str(root_manifest_source).expect("解析根 Cargo.toml 失败");
    let mut out = HashMap::new();
    let Some(ws_deps) = table
        .get("workspace")
        .and_then(Value::as_table)
        .and_then(|ws| ws.get("dependencies"))
        .and_then(Value::as_table)
    else {
        return out;
    };
    for (key, spec) in ws_deps {
        let tbl = spec.as_table();
        let actual = tbl
            .and_then(|t| t.get("package"))
            .and_then(Value::as_str)
            .unwrap_or(key.as_str());
        let default_features = read_default_features_flag(tbl).unwrap_or(true);
        let features = extract_str_array(tbl.and_then(|t| t.get("features")));
        out.insert(
            key.clone(),
            WorkspaceDepSpec {
                pkg: normalize_crate_name(actual),
                default_features,
                features,
            },
        );
    }
    out
}

fn resolve_dep_spec(
    alias: &str,
    spec: &Value,
    ws_deps: Option<&HashMap<String, WorkspaceDepSpec>>,
) -> DepSpec {
    let tbl = spec.as_table();
    let inherit_ws = tbl
        .and_then(|t| t.get("workspace"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let optional = tbl
        .and_then(|t| t.get("optional"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let member_default = read_default_features_flag(tbl);
    let member_features = extract_str_array(tbl.and_then(|t| t.get("features")));

    let (pkg, default_features, features) = if inherit_ws {
        let ws_dep = ws_deps
            .and_then(|map| map.get(alias))
            .unwrap_or_else(|| {
                panic!(
                    "依赖 `{alias}` 声明 workspace = true，但根 Cargo.toml [workspace.dependencies] 缺少该条目"
                )
            });
        // Cargo 继承语义：workspace 未设 default-features = false 时成员无法关闭默认特性；
        // 若 workspace 设为 false，则仅当成员显式设 default-features = true 时才启用。
        let merged_default = ws_dep.default_features || member_default.unwrap_or(false);
        let mut merged_features = ws_dep.features.clone();
        for feat in member_features {
            if !merged_features.contains(&feat) {
                merged_features.push(feat);
            }
        }
        let pkg = tbl
            .and_then(|t| t.get("package"))
            .and_then(Value::as_str)
            .map(normalize_crate_name)
            .unwrap_or_else(|| ws_dep.pkg.clone());
        (pkg, merged_default, merged_features)
    } else {
        let actual = tbl
            .and_then(|t| t.get("package"))
            .and_then(Value::as_str)
            .unwrap_or(alias);
        (
            normalize_crate_name(actual),
            member_default.unwrap_or(true),
            member_features,
        )
    };

    DepSpec {
        alias: alias.to_owned(),
        pkg,
        optional,
        default_features,
        features,
    }
}

fn collect_dep_specs(
    table: &Table,
    ws_deps: Option<&HashMap<String, WorkspaceDepSpec>>,
    out: &mut Vec<DepSpec>,
) {
    for (alias, spec) in table {
        out.push(resolve_dep_spec(alias, spec, ws_deps));
    }
}

/// 解析单个 `Cargo.toml` 的全部生产依赖表（`[dependencies]`、`[target.*.dependencies]`）与 `[features]`，
/// 当提供 `ws_deps` 时按 Cargo 规则合并 `[workspace.dependencies]` 继承项。
pub(super) fn parse_manifest_deps_with_workspace(
    manifest_source: &str,
    ws_deps: Option<&HashMap<String, WorkspaceDepSpec>>,
) -> WorkspaceManifest {
    let table: Table = toml::from_str(manifest_source).expect("解析 Cargo.toml 失败");
    let mut deps = Vec::new();
    if let Some(normal) = table.get("dependencies").and_then(Value::as_table) {
        collect_dep_specs(normal, ws_deps, &mut deps);
    }
    if let Some(targets) = table.get("target").and_then(Value::as_table) {
        for target_cfg in targets.values().filter_map(Value::as_table) {
            if let Some(normal) = target_cfg.get("dependencies").and_then(Value::as_table) {
                collect_dep_specs(normal, ws_deps, &mut deps);
            }
        }
    }
    let mut features = HashMap::new();
    if let Some(feat_table) = table.get("features").and_then(Value::as_table) {
        for (name, val) in feat_table {
            features.insert(name.clone(), extract_str_array(Some(val)));
        }
    }
    WorkspaceManifest { deps, features }
}

/// 解析单个独立 `Cargo.toml`（不依赖根 `[workspace.dependencies]`）。
pub(super) fn parse_manifest_deps(manifest_source: &str) -> WorkspaceManifest {
    parse_manifest_deps_with_workspace(manifest_source, None)
}

/// 在给定已激活 feature 集合下，计算单个 manifest 的激活依赖别名与跨依赖传递的 `(dep_pkg, sub_feature)`。
fn resolve_manifest_active_deps(
    manifest: &WorkspaceManifest,
    initial_features: &BTreeSet<String>,
) -> (BTreeSet<String>, Vec<(String, String)>) {
    let mut active_feats = initial_features.clone();
    let mut active_aliases: BTreeSet<String> = manifest
        .deps
        .iter()
        .filter(|d| !d.optional)
        .map(|d| d.alias.clone())
        .collect();
    let optional_aliases: BTreeSet<&str> = manifest
        .deps
        .iter()
        .filter(|d| d.optional)
        .map(|d| d.alias.as_str())
        .collect();
    let mut forwarded: Vec<(String, String)> = Vec::new();
    let mut seen_forwarded: BTreeSet<(String, String)> = BTreeSet::new();

    let mut changed = true;
    while changed {
        changed = false;
        let current: Vec<String> = active_feats.iter().cloned().collect();
        for feat in current {
            if optional_aliases.contains(feat.as_str()) && active_aliases.insert(feat.clone()) {
                changed = true;
            }
            let Some(items) = manifest.features.get(&feat) else {
                continue;
            };
            for item in items {
                if let Some(dep_alias) = item.strip_prefix("dep:") {
                    if optional_aliases.contains(dep_alias)
                        && active_aliases.insert(dep_alias.to_owned())
                    {
                        changed = true;
                    }
                } else if let Some((lhs, sub)) = item.split_once('/') {
                    let (dep_alias, weak) = match lhs.strip_suffix('?') {
                        Some(name) => (name, true),
                        None => (lhs, false),
                    };
                    if !weak
                        && optional_aliases.contains(dep_alias)
                        && active_aliases.insert(dep_alias.to_owned())
                    {
                        changed = true;
                    }
                    if active_aliases.contains(dep_alias) {
                        for dep in manifest.deps.iter().filter(|d| d.alias == dep_alias) {
                            let pair = (dep.pkg.clone(), sub.to_owned());
                            if seen_forwarded.insert(pair.clone()) {
                                forwarded.push(pair);
                            }
                        }
                    }
                } else {
                    if active_feats.insert(item.clone()) {
                        changed = true;
                    }
                    if optional_aliases.contains(item.as_str())
                        && active_aliases.insert(item.clone())
                    {
                        changed = true;
                    }
                }
            }
        }
    }
    (active_aliases, forwarded)
}

fn split_prod_deps(manifest: &WorkspaceManifest) -> ParsedProdDeps {
    let mut initial = BTreeSet::new();
    initial.insert("default".to_owned());
    let (active_aliases, _) = resolve_manifest_active_deps(manifest, &initial);

    let mut default_active = Vec::new();
    let mut optional_inactive = Vec::new();
    for dep in &manifest.deps {
        if active_aliases.contains(&dep.alias) {
            default_active.push(dep.pkg.clone());
        } else {
            optional_inactive.push(dep.pkg.clone());
        }
    }
    default_active.sort();
    default_active.dedup();
    optional_inactive.sort();
    optional_inactive.dedup();
    optional_inactive.retain(|pkg| !default_active.contains(pkg));
    ParsedProdDeps {
        default_active,
        optional_inactive,
    }
}

/// 解析单个 `Cargo.toml` 的生产依赖（采集 `[dependencies]` 与 `[target.*.dependencies]`，
/// 严格区分默认激活依赖与未被 `[features].default` 激活的 `optional = true` 依赖，
/// 支持 `[workspace.dependencies]` 继承与 `package = "..."` 改名归一化，排除 `[dev-dependencies]` 与 `[build-dependencies]`）。
pub(super) fn parse_prod_deps_with_workspace(
    manifest_source: &str,
    ws_deps: Option<&HashMap<String, WorkspaceDepSpec>>,
) -> ParsedProdDeps {
    let manifest = parse_manifest_deps_with_workspace(manifest_source, ws_deps);
    split_prod_deps(&manifest)
}

/// 解析单个独立 `Cargo.toml` 的生产依赖（不依赖根 `[workspace.dependencies]`）。
pub(super) fn parse_prod_deps(manifest_source: &str) -> ParsedProdDeps {
    parse_prod_deps_with_workspace(manifest_source, None)
}

pub(super) fn load_workspace_manifests(root: &Path) -> HashMap<String, WorkspaceManifest> {
    let root_manifest_text =
        std::fs::read_to_string(root.join("Cargo.toml")).expect("读取根 Cargo.toml 失败");
    let ws_deps = parse_workspace_deps(&root_manifest_text);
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
            map.insert(
                name,
                parse_manifest_deps_with_workspace(&text, Some(&ws_deps)),
            );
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
        map.insert(
            name,
            parse_manifest_deps_with_workspace(&text, Some(&ws_deps)),
        );
    }
    map
}

pub(super) fn load_workspace_prod_deps_split(root: &Path) -> HashMap<String, ParsedProdDeps> {
    load_workspace_manifests(root)
        .into_iter()
        .map(|(name, manifest)| (name, split_prod_deps(&manifest)))
        .collect()
}

pub(super) fn load_workspace_prod_manifests(root: &Path) -> HashMap<String, Vec<String>> {
    load_workspace_prod_deps_split(root)
        .into_iter()
        .map(|(k, v)| (k, v.default_active))
        .collect()
}

/// 结合工作区 `Cargo.toml` 默认激活特征传播与 `Cargo.lock` 外部传递依赖，构造 `root` 的默认构建依赖闭包图。
///
/// 对工作区成员仅保留从 `root` 默认构建实际激活的边（不混入未启用的 `optional = true` 或 `[dev-dependencies]`），
/// 同时完整追踪下游通过 `features = [...]` 或 `dep/feature` 激活上游可选依赖的路径；
/// 对工作区外第三方 crate 仍复用 `Cargo.lock` 全量传递边以拦截间接引入。
pub(super) fn build_default_closure_graph(
    ws: &HashMap<String, WorkspaceManifest>,
    lock_deps: &HashMap<String, Vec<String>>,
    root: &str,
) -> HashMap<String, Vec<String>> {
    let root_norm = normalize_crate_name(root);
    let mut reachable: BTreeSet<String> = BTreeSet::new();
    let mut active_features: HashMap<String, BTreeSet<String>> = HashMap::new();
    reachable.insert(root_norm.clone());
    active_features
        .entry(root_norm)
        .or_default()
        .insert("default".to_owned());

    let mut resolved_edges: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut changed = true;
    while changed {
        changed = false;
        let current_pkgs: Vec<String> = reachable.iter().cloned().collect();
        for pkg in current_pkgs {
            let Some(manifest) = ws.get(&pkg) else {
                continue;
            };
            let feats = active_features.get(&pkg).cloned().unwrap_or_default();
            let (active_aliases, forwarded) = resolve_manifest_active_deps(manifest, &feats);
            let edges = resolved_edges.entry(pkg.clone()).or_default();
            for dep in &manifest.deps {
                if !active_aliases.contains(&dep.alias) {
                    continue;
                }
                if edges.insert(dep.pkg.clone()) {
                    changed = true;
                }
                if ws.contains_key(&dep.pkg) {
                    if reachable.insert(dep.pkg.clone()) {
                        changed = true;
                    }
                    let dep_feats = active_features.entry(dep.pkg.clone()).or_default();
                    if dep.default_features && dep_feats.insert("default".to_owned()) {
                        changed = true;
                    }
                    for f in &dep.features {
                        if dep_feats.insert(f.clone()) {
                            changed = true;
                        }
                    }
                }
            }
            for (dep_pkg, sub_feat) in forwarded {
                if ws.contains_key(&dep_pkg)
                    && active_features.entry(dep_pkg).or_default().insert(sub_feat)
                {
                    changed = true;
                }
            }
        }
    }

    let mut graph = lock_deps.clone();
    for ws_pkg in ws.keys() {
        let mut deps: Vec<String> = resolved_edges
            .remove(ws_pkg)
            .map(|s| s.into_iter().collect())
            .unwrap_or_default();
        deps.sort();
        graph.insert(ws_pkg.clone(), deps);
    }
    graph
}

pub(super) fn load_cargo_lock_deps(root: &Path) -> HashMap<String, Vec<String>> {
    let text = std::fs::read_to_string(root.join("Cargo.lock")).expect("读取 Cargo.lock 失败");
    let table: Table = toml::from_str(&text).expect("解析 Cargo.lock 失败");
    let packages = table
        .get("package")
        .and_then(Value::as_array)
        .expect("Cargo.lock 缺少 [[package]]");
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for pkg in packages {
        let Some(name) = pkg.get("name").and_then(Value::as_str) else {
            continue;
        };
        let norm_name = normalize_crate_name(name);
        let deps = pkg
            .get("dependencies")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|entry| normalize_crate_name(entry.split(' ').next().unwrap_or(entry)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        map.entry(norm_name).or_default().extend(deps);
    }
    for deps in map.values_mut() {
        deps.sort();
        deps.dedup();
    }
    map
}

pub(super) fn closure_hits(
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

pub(super) fn missing_provider_common_dep(manifests: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut missing = Vec::new();
    for (pkg, deps) in manifests {
        if pkg.starts_with("provider-")
            && pkg != "provider-common"
            && !deps.iter().any(|d| d == "provider-common")
        {
            missing.push(pkg.clone());
        }
    }
    missing.sort();
    missing
}

pub(super) fn find_fn_defs_matching(
    source: &str,
    pred: impl Fn(&str) -> bool,
) -> Vec<(usize, String)> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if let TokKind::Ident(kw) = &toks[i].kind
            && kw == "fn"
            && let TokKind::Ident(name) = &toks[i + 1].kind
            && pred(name)
        {
            hits.push((toks[i].line, name.clone()));
        }
    }
    hits
}

pub(super) fn find_const_def(source: &str, const_name: &str) -> Vec<usize> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        if let TokKind::Ident(kw) = &toks[i].kind
            && kw == "const"
            && let TokKind::Ident(name) = &toks[i + 1].kind
            && name == const_name
        {
            hits.push(toks[i].line);
        }
    }
    hits
}

pub(super) fn find_ident_refs(source: &str, ident: &str) -> Vec<usize> {
    prod_tokens(source)
        .into_iter()
        .filter_map(|tok| match tok.kind {
            TokKind::Ident(id) if id == ident => Some(tok.line),
            _ => None,
        })
        .collect()
}

pub(super) fn is_forbidden_command_lexer_fn(name: &str) -> bool {
    name.starts_with("has_unquoted_redirection_or_wildcard")
        || name.starts_with("extract_safe_command_prefix")
        || name.starts_with("matches_remembered_command_prefix")
        || name.starts_with("is_builtin_read_only_command")
        || name.starts_with("inspect_command_high_risk_baseline")
        || matches!(name, "normalize_program_name" | "normalize_program_base")
}

pub(super) fn find_duplicate_program_normalizer_refs(source: &str) -> Vec<(usize, String)> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    for i in 0..toks.len() {
        if let TokKind::Ident(kw) = &toks[i].kind
            && kw == "fn"
            && let Some(TokKind::Ident(name)) = toks.get(i + 1).map(|t| &t.kind)
            && matches!(
                name.as_str(),
                "normalize_program_base" | "normalize_program_name"
            )
        {
            hits.push((toks[i].line, format!("fn {name}")));
        }
        if let TokKind::StrLit(lit) = &toks[i].kind
            && matches!(lit.as_str(), ".exe" | ".cmd" | ".bat" | ".com")
        {
            hits.push((toks[i].line, format!("\"{lit}\"")));
        }
    }
    hits
}

fn is_forbidden_tool_ident(ident: &str) -> bool {
    matches!(
        ident,
        "TOOL_READ"
            | "TOOL_WRITE"
            | "TOOL_EDIT"
            | "TOOL_GREP"
            | "TOOL_FIND"
            | "TOOL_EXEC"
            | "TOOL_TERMINALS"
    )
}

pub(super) fn find_hardcoded_builtin_tool_refs(source: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    for tok in prod_tokens(source) {
        match tok.kind {
            TokKind::StrLit(s) if BUILTIN_TOOL_LITERALS.contains(&s.as_str()) => {
                hits.push((tok.line, format!("\"{s}\"")));
            }
            TokKind::Ident(id) if is_forbidden_tool_ident(&id) => {
                hits.push((tok.line, id));
            }
            _ => {}
        }
    }
    hits
}

pub(super) fn workspace_src_dirs_except(root: &Path, excluded_crate: &str) -> Vec<PathBuf> {
    let mut scan_dirs = vec![root.join("src-tauri/src")];
    for entry in std::fs::read_dir(root.join("crates")).expect("读取 crates/ 失败") {
        let dir = entry.expect("读取目录项失败").path();
        if dir.file_name().and_then(|n| n.to_str()) == Some(excluded_crate) {
            continue;
        }
        scan_dirs.push(dir.join("src"));
    }
    scan_dirs
}

pub(super) fn find_scattered_poison_recoveries(source: &str) -> Vec<(usize, String)> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    let mut i = 0usize;
    while i < toks.len() {
        if let TokKind::Ident(id) = &toks[i].kind {
            if id == "PoisonError" {
                hits.push((toks[i].line, "PoisonError".to_owned()));
                i += 1;
                continue;
            }
            if id == "unwrap_or_else"
                && i >= 4
                && toks[i - 1].kind == TokKind::Punct('.')
                && toks[i - 2].kind == TokKind::Punct(')')
                && toks[i - 3].kind == TokKind::Punct('(')
                && matches!(
                    &toks[i - 4].kind,
                    TokKind::Ident(m) if matches!(m.as_str(), "lock" | "read" | "write")
                )
                && toks
                    .get(i + 1)
                    .is_some_and(|t| t.kind == TokKind::Punct('('))
            {
                let close = matching_close(&toks, i + 1).min(toks.len());
                if toks[i + 2..close]
                    .iter()
                    .any(|t| t.kind == TokKind::Ident("into_inner".to_owned()))
                {
                    hits.push((toks[i].line, "unwrap_or_else(...into_inner)".to_owned()));
                    i = close + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    hits
}

pub(super) fn find_let_underscore_must_use_allows(source: &str) -> Vec<usize> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    let mut i = 0usize;
    while i + 1 < toks.len() {
        if toks[i].kind == TokKind::Punct('#') {
            let bracket_idx = if toks[i + 1].kind == TokKind::Punct('[') {
                Some(i + 1)
            } else if toks[i + 1].kind == TokKind::Punct('!')
                && toks
                    .get(i + 2)
                    .is_some_and(|t| t.kind == TokKind::Punct('['))
            {
                Some(i + 2)
            } else {
                None
            };
            if let Some(open) = bracket_idx {
                let close = matching_close(&toks, open).min(toks.len());
                let body = &toks[open + 1..close];
                let has_allow_or_expect = body.iter().any(
                    |t| matches!(&t.kind, TokKind::Ident(id) if id == "allow" || id == "expect"),
                );
                let targets_lint = body.iter().enumerate().any(|(idx, t)| match &t.kind {
                    TokKind::Ident(id) if id == "let_underscore_must_use" || id == "warnings" => {
                        true
                    }
                    TokKind::Ident(id) if id == "restriction" => {
                        idx >= 3
                            && body[idx - 1].kind == TokKind::Punct(':')
                            && body[idx - 2].kind == TokKind::Punct(':')
                            && body[idx - 3].kind == TokKind::Ident("clippy".to_owned())
                    }
                    _ => false,
                });
                if has_allow_or_expect && targets_lint {
                    hits.push(toks[i].line);
                }
                i = close + 1;
                continue;
            }
        }
        i += 1;
    }
    hits
}

/// 校验 crate 根入口文件是否在文件根作用域（`brace_depth == 0`）对生产代码（`not(test)`）
/// 声明了 `#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]`。
pub(super) fn has_prod_let_underscore_must_use_deny(source: &str) -> bool {
    let toks = prod_tokens(source);
    let expected: &[TokKind] = &[
        TokKind::Ident("cfg_attr".to_owned()),
        TokKind::Punct('('),
        TokKind::Ident("not".to_owned()),
        TokKind::Punct('('),
        TokKind::Ident("test".to_owned()),
        TokKind::Punct(')'),
        TokKind::Punct(','),
        TokKind::Ident("deny".to_owned()),
        TokKind::Punct('('),
        TokKind::Ident("clippy".to_owned()),
        TokKind::Punct(':'),
        TokKind::Punct(':'),
        TokKind::Ident("let_underscore_must_use".to_owned()),
        TokKind::Punct(')'),
        TokKind::Punct(')'),
    ];
    let mut brace_depth = 0usize;
    let mut i = 0usize;
    while i < toks.len() {
        match toks[i].kind {
            TokKind::Punct('{') => {
                brace_depth += 1;
                i += 1;
                continue;
            }
            TokKind::Punct('}') => {
                brace_depth = brace_depth.saturating_sub(1);
                i += 1;
                continue;
            }
            TokKind::Punct('#')
                if brace_depth == 0
                    && i + 2 < toks.len()
                    && toks[i + 1].kind == TokKind::Punct('!')
                    && toks[i + 2].kind == TokKind::Punct('[') =>
            {
                let open = i + 2;
                let close = matching_close(&toks, open).min(toks.len());
                let body = &toks[open + 1..close];
                if body.len() == expected.len()
                    && body.iter().zip(expected).all(|(t, want)| t.kind == *want)
                {
                    return true;
                }
                i = close + 1;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// 从根 `Cargo.toml` `[workspace].members` 解析全部成员目录（展开 `dir/*` 通配并排除 `[workspace].exclude`）。
pub(super) fn workspace_member_dirs(root: &Path) -> Vec<PathBuf> {
    let raw = std::fs::read_to_string(root.join("Cargo.toml")).expect("读取根 Cargo.toml 失败");
    let doc: Table = raw.parse().expect("解析根 Cargo.toml 失败");
    let ws = doc
        .get("workspace")
        .and_then(Value::as_table)
        .expect("根 Cargo.toml 缺少 [workspace]");
    let excluded: BTreeSet<PathBuf> = ws
        .get("exclude")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| root.join(s))
        .collect();

    let mut dirs = BTreeSet::new();
    for pat in ws
        .get("members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if let Some(prefix) = pat.strip_suffix("/*") {
            let parent = root.join(prefix);
            if parent.is_dir() {
                for entry in std::fs::read_dir(&parent).expect("读取 workspace 成员目录失败")
                {
                    let p = entry.expect("读取目录项失败").path();
                    if p.is_dir() && p.join("Cargo.toml").is_file() && !excluded.contains(&p) {
                        dirs.insert(p);
                    }
                }
            }
        } else {
            let p = root.join(pat);
            if p.join("Cargo.toml").is_file() && !excluded.contains(&p) {
                dirs.insert(p);
            }
        }
    }
    dirs.into_iter().collect()
}

/// 按 Cargo 目标发现规则枚举单个 crate 的全部生产目标根入口（`[lib]`、`[[bin]]` 与自动发现的 `src/lib.rs`、`src/main.rs`、`src/bin/*.rs`、`src/bin/*/main.rs`）。
pub(super) fn collect_member_prod_entrypoints(member_dir: &Path) -> Vec<PathBuf> {
    let manifest_path = member_dir.join("Cargo.toml");
    let raw = std::fs::read_to_string(&manifest_path).expect("读取成员 Cargo.toml 失败");
    let doc: Table = raw.parse().expect("解析成员 Cargo.toml 失败");
    let pkg = doc.get("package").and_then(Value::as_table);
    let pkg_name = pkg
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let autobins = pkg
        .and_then(|p| p.get("autobins"))
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let mut out = BTreeSet::new();
    if let Some(lib_path) = doc
        .get("lib")
        .and_then(Value::as_table)
        .and_then(|t| t.get("path"))
        .and_then(Value::as_str)
    {
        out.insert(member_dir.join(lib_path));
    } else if member_dir.join("src/lib.rs").is_file() {
        out.insert(member_dir.join("src/lib.rs"));
    }

    if let Some(bins) = doc.get("bin").and_then(Value::as_array) {
        for bin in bins.iter().filter_map(Value::as_table) {
            if let Some(p) = bin.get("path").and_then(Value::as_str) {
                out.insert(member_dir.join(p));
                continue;
            }
            if let Some(name) = bin.get("name").and_then(Value::as_str) {
                let cands = [
                    member_dir.join(format!("src/bin/{name}.rs")),
                    member_dir.join(format!("src/bin/{name}/main.rs")),
                    member_dir.join("src/main.rs"),
                ];
                for cand in cands {
                    if cand.is_file()
                        && (cand != member_dir.join("src/main.rs") || name == pkg_name)
                    {
                        out.insert(cand);
                        break;
                    }
                }
            }
        }
    }

    if autobins {
        let default_main = member_dir.join("src/main.rs");
        if default_main.is_file() {
            out.insert(default_main);
        }
        let bin_dir = member_dir.join("src/bin");
        if bin_dir.is_dir() {
            for entry in std::fs::read_dir(&bin_dir).expect("读取 src/bin 失败") {
                let p = entry.expect("读取 src/bin 项失败").path();
                if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("rs") {
                    out.insert(p);
                } else if p.is_dir() && p.join("main.rs").is_file() {
                    out.insert(p.join("main.rs"));
                }
            }
        }
    }
    out.into_iter().collect()
}

/// 枚举整个 workspace 所有成员的生产 `[lib]` / `[[bin]]` 入口文件。
pub(super) fn workspace_prod_target_entrypoints(root: &Path) -> Vec<PathBuf> {
    let mut out = BTreeSet::new();
    for member in workspace_member_dirs(root) {
        for entry in collect_member_prod_entrypoints(&member) {
            out.insert(entry);
        }
    }
    out.into_iter().collect()
}

pub(super) fn find_boundary_sentinel_refs(
    source: &str,
    check_fn_boundary: bool,
) -> Vec<(usize, String)> {
    let toks = prod_tokens(source);
    let mut hits = Vec::new();
    for i in 0..toks.len() {
        if let TokKind::Ident(id) = &toks[i].kind {
            if id == "is_step_boundary_marker" {
                hits.push((toks[i].line, id.clone()));
            }
            if id == "StepTrace"
                && toks
                    .get(i + 1)
                    .is_some_and(|t| t.kind == TokKind::Punct(':'))
                && toks
                    .get(i + 2)
                    .is_some_and(|t| t.kind == TokKind::Punct(':'))
                && toks
                    .get(i + 3)
                    .is_some_and(|t| t.kind == TokKind::Ident("boundary".to_owned()))
            {
                hits.push((toks[i].line, "StepTrace::boundary".to_owned()));
            }
            if check_fn_boundary
                && id == "fn"
                && toks
                    .get(i + 1)
                    .is_some_and(|t| t.kind == TokKind::Ident("boundary".to_owned()))
            {
                hits.push((toks[i].line, "fn boundary".to_owned()));
            }
        }
    }
    hits
}
