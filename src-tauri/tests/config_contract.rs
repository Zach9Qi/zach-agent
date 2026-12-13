//! `capabilities/default.json` 最小权限与 `build.rs` / `lib.rs` / `commands.rs` / `permissions/` 命令注册一致性校验。

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

const EXPECTED_COMMANDS: &[&str] = &[
    "app_info",
    "get_runtime_status",
    "save_provider_profile",
    "delete_provider_profile",
    "set_active_model",
    "set_reasoning_effort",
    "set_model_favorite",
    "set_max_steps",
    "get_terminal_shells",
    "set_terminal_shell",
    "sync_provider_models",
    "refresh_provider_models",
    "test_provider_model",
    "get_security_policy",
    "save_security_policy",
    "revoke_workspace_trust",
    "send_message",
    "cancel_run",
    "list_sessions",
    "get_session_detail",
    "rename_session",
    "delete_session",
    "set_session_workspace",
    "set_session_approval_mode",
    "resolve_approval",
    "preview_rewind",
    "rewind_session",
    "compact_session",
    "set_compaction_settings",
    "get_attachment_data",
    "pick_image_files",
    "watch_image_drops",
    "terminal_create",
    "terminal_attach",
    "terminal_watch_status",
    "terminal_write_input",
    "terminal_resize",
    "terminal_close",
    "terminal_list_sessions",
];

pub(crate) const EXPECTED_WINDOW_PERMISSIONS: &[&str] = &[
    "core:window:allow-start-dragging",
    "core:window:allow-minimize",
    "core:window:allow-toggle-maximize",
    "core:window:allow-internal-toggle-maximize",
    "core:window:allow-is-maximized",
    "core:window:allow-close",
    "core:window:allow-set-background-color",
    "core:webview:allow-set-webview-background-color",
];

pub(crate) const EXPECTED_PLUGIN_PERMISSIONS: &[&str] =
    &["dialog:allow-open", "opener:allow-open-url"];

const FORBIDDEN_BROAD_PERMISSIONS: &[&str] = &["core:default", "dialog:default", "opener:default"];

#[derive(Debug, Clone, PartialEq)]
struct PermissionEntry {
    identifier: String,
    allow: Option<Vec<Value>>,
    deny: Option<Vec<Value>>,
}

fn parse_scope_list(entry: &Value, key: &str) -> Result<Option<Vec<Value>>, String> {
    match entry.get(key) {
        None => Ok(None),
        Some(Value::Array(items)) => Ok(Some(items.clone())),
        Some(other) => Err(format!("对象条目的 {key} 必须是数组：{other}")),
    }
}

fn parse_permission_entry(entry: &Value) -> Result<PermissionEntry, String> {
    match entry {
        Value::String(identifier) => Ok(PermissionEntry {
            identifier: identifier.clone(),
            allow: None,
            deny: None,
        }),
        Value::Object(map) => {
            if let Some(extra) = map
                .keys()
                .find(|key| !matches!(key.as_str(), "identifier" | "allow" | "deny"))
            {
                return Err(format!("对象条目出现未知键 `{extra}`：{entry}"));
            }
            let identifier = match map.get("identifier") {
                Some(Value::String(identifier)) => identifier.clone(),
                Some(other) => return Err(format!("对象条目的 identifier 必须是字符串：{other}")),
                None => return Err(format!("对象条目缺少 identifier：{entry}")),
            };
            Ok(PermissionEntry {
                identifier,
                allow: parse_scope_list(entry, "allow")?,
                deny: parse_scope_list(entry, "deny")?,
            })
        }
        other => Err(format!(
            "capability 条目只能是字符串或 {{ identifier, allow?, deny? }} 对象：{other}"
        )),
    }
}

fn default_capability_permissions() -> Vec<PermissionEntry> {
    let cap = read_json("capabilities/default.json");
    cap["permissions"]
        .as_array()
        .expect("capabilities/default.json 缺少 permissions 数组")
        .iter()
        .map(parse_permission_entry)
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|err| panic!("capabilities/default.json 条目形状不合契约：{err}"))
}

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read_text(relative: &str) -> String {
    let path = manifest_dir().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", path.display()))
}

fn read_json(relative: &str) -> Value {
    let text = read_text(relative);
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("{relative} 不是合法 JSON：{err}"))
}

fn command_to_allow_permission(cmd: &str) -> String {
    format!("allow-{}", cmd.replace('_', "-"))
}

fn parse_build_rs_commands(source: &str) -> Vec<String> {
    let start = source
        .find(".commands(&[")
        .expect("build.rs 必须调用 AppManifest::new().commands(&[...])");
    let rest = &source[start + ".commands(&[".len()..];
    let end = rest
        .find("])")
        .expect("build.rs 中 .commands(&[...]) 未闭合");
    let body = &rest[..end];
    let mut cmds = Vec::new();
    let mut iter = body.chars();
    while let Some(ch) = iter.next() {
        if ch == '"' {
            let mut literal = String::new();
            for next in iter.by_ref() {
                if next == '"' {
                    break;
                }
                literal.push(next);
            }
            cmds.push(literal);
        }
    }
    cmds
}

fn parse_generate_handler_commands(source: &str) -> Vec<String> {
    let start = source
        .find("generate_handler![")
        .expect("lib.rs 必须调用 tauri::generate_handler![...]");
    let rest = &source[start + "generate_handler![".len()..];
    let end = rest
        .find(']')
        .expect("lib.rs 中 generate_handler![...] 未闭合");
    rest[..end]
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|entry| entry.rsplit("::").next().unwrap_or(entry).to_owned())
        .collect()
}

fn parse_command_fn_names(source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.trim().starts_with("#[tauri::command") {
            for candidate in &lines[i + 1..] {
                if let Some(after_fn) = candidate.trim().split_once("fn ").map(|(_, tail)| tail) {
                    let name: String = after_fn
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if !name.is_empty() {
                        out.push(name);
                    }
                    break;
                }
            }
        }
    }
    out
}

#[test]
fn capabilities_directory_contains_only_default_json() {
    let dir = manifest_dir().join("capabilities");
    let mut entries: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", dir.display()))
        .map(|entry| {
            entry
                .expect("读取 capabilities 目录项失败")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        vec!["default.json".to_owned()],
        "src-tauri/capabilities/ 仅允许存在 default.json（防止侧门放权）"
    );
}

#[test]
fn default_capability_enforces_least_privilege_for_main_window() {
    let capability = read_json("capabilities/default.json");
    let windows: Vec<&str> = capability["windows"]
        .as_array()
        .expect("capabilities/default.json 缺少 windows 数组")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(windows, ["main"], "capability 仅允许绑定 main 窗口");

    let entries = default_capability_permissions();
    for entry in &entries {
        let perm = entry.identifier.as_str();
        assert!(
            !FORBIDDEN_BROAD_PERMISSIONS.contains(&perm),
            "禁止授予宽泛权限：{perm}"
        );
        assert!(
            !perm.starts_with("core:event:") && !perm.contains('*'),
            "禁止授予事件或通配权限：{perm}"
        );
        if perm != "opener:allow-open-url" {
            assert!(
                entry.allow.is_none() && entry.deny.is_none(),
                "只有 opener:allow-open-url 需要 scope：{entry:?}"
            );
        }
    }

    let opener: Vec<&PermissionEntry> = entries
        .iter()
        .filter(|e| e.identifier.starts_with("opener:"))
        .collect();
    assert_eq!(opener.len(), 1);
    assert_eq!(opener[0].identifier, "opener:allow-open-url");
    assert_eq!(
        opener[0].allow,
        Some(vec![
            serde_json::json!({ "url": "https://*" }),
            serde_json::json!({ "url": "http://*" }),
        ])
    );
    assert_eq!(opener[0].deny, None);

    // capability 放行的协议集合必须覆盖终端 OSC 8 允许白名单。
    let opener_schemes: BTreeSet<String> = opener[0]
        .allow
        .as_ref()
        .expect("opener:allow-open-url 必须显式声明 allow")
        .iter()
        .map(|item| {
            item["url"]
                .as_str()
                .expect("opener allow 条目必须包含字符串 url")
                .strip_suffix('*')
                .expect("opener url scope 应以 * 结尾")
                .to_ascii_lowercase()
        })
        .collect();
    for &scheme in terminal_pty::ALLOWED_OSC8_SCHEMES {
        assert!(
            opener_schemes.contains(&scheme.to_ascii_lowercase()),
            "OSC 8 白名单协议 `{scheme}` 未在 capabilities/default.json 授权"
        );
    }

    let permissions: Vec<&str> = entries.iter().map(|e| e.identifier.as_str()).collect();
    let actual: BTreeSet<String> = permissions.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(actual.len(), permissions.len(), "capability 条目不得重复");

    let expected: BTreeSet<String> = EXPECTED_WINDOW_PERMISSIONS
        .iter()
        .chain(EXPECTED_PLUGIN_PERMISSIONS.iter())
        .map(|s| (*s).to_owned())
        .chain(
            EXPECTED_COMMANDS
                .iter()
                .map(|c| command_to_allow_permission(c)),
        )
        .collect();
    assert_eq!(
        actual, expected,
        "capabilities/default.json 权限集合必须与最小授权契约完全一致"
    );
}

#[test]
fn build_rs_commands_lib_commands_and_capabilities_are_in_sync() {
    let expected_cmds: BTreeSet<String> =
        EXPECTED_COMMANDS.iter().map(|s| (*s).to_owned()).collect();

    let build_cmds: BTreeSet<String> = parse_build_rs_commands(&read_text("build.rs"))
        .into_iter()
        .collect();
    assert_eq!(build_cmds, expected_cmds, "build.rs 命令列表不一致");

    let handler_cmds: BTreeSet<String> = parse_generate_handler_commands(&read_text("src/lib.rs"))
        .into_iter()
        .collect();
    assert_eq!(
        handler_cmds, expected_cmds,
        "lib.rs generate_handler! 命令列表不一致"
    );

    let defined_cmds: BTreeSet<String> = parse_command_fn_names(&read_text("src/commands.rs"))
        .into_iter()
        .collect();
    assert_eq!(
        defined_cmds, expected_cmds,
        "src/commands.rs #[tauri::command] 定义不一致"
    );

    let app_perms: BTreeSet<String> = default_capability_permissions()
        .into_iter()
        .map(|e| e.identifier)
        .filter(|p| p.starts_with("allow-"))
        .collect();
    let expected_app_perms: BTreeSet<String> = expected_cmds
        .iter()
        .map(|c| command_to_allow_permission(c))
        .collect();
    assert_eq!(
        app_perms, expected_app_perms,
        "capabilities/default.json 应用命令权限不一致"
    );

    let autogen_dir = manifest_dir().join("permissions").join("autogenerated");
    let actual_autogen_files: BTreeSet<String> = std::fs::read_dir(&autogen_dir)
        .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", autogen_dir.display()))
        .map(|entry| {
            entry
                .expect("读取 permissions/autogenerated 目录项失败")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let expected_autogen_files: BTreeSet<String> = expected_cmds
        .iter()
        .map(|cmd| format!("{cmd}.toml"))
        .collect();
    assert_eq!(
        actual_autogen_files, expected_autogen_files,
        "permissions/autogenerated/*.toml 与命令列表不一致"
    );
    for cmd in &expected_cmds {
        let perm_text = read_text(&format!("permissions/autogenerated/{cmd}.toml"));
        let allow_id = command_to_allow_permission(cmd);
        assert!(perm_text.contains(&format!("identifier = \"{allow_id}\"")));
        assert!(perm_text.contains(&format!("commands.allow = [\"{cmd}\"]")));
    }
}
