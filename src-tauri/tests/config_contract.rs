//! `capabilities/default.json` 最小权限与 `build.rs` / `lib.rs` / `commands/` / `permissions/` 命令注册一致性校验。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

pub(crate) const EXPECTED_COMMANDS: &[&str] = &[
    "app_info",
    "get_runtime_status",
    "save_provider_profile",
    "delete_provider_profile",
    "set_active_model",
    "set_reasoning_effort",
    "set_default_model_policy",
    "set_default_reasoning_effort",
    "apply_chat_defaults",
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
    "set_workspace_content_trust",
    "list_presets",
    "set_session_preset",
    "get_effective_prompt_preview",
    "get_prompt_assets_snapshot",
    "save_prompt_asset",
    "delete_prompt_asset",
    "import_skill_directory",
    "update_prompt_settings",
    "open_prompt_assets_dir",
    "send_message",
    "resume_session",
    "skip_retry_wait",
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
    "pick_image_files",
    "read_image_files",
    "copy_image",
    "save_image",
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

pub(crate) const EXPECTED_PLUGIN_PERMISSIONS: &[&str] = &[
    "core:event:allow-listen",
    "core:event:allow-unlisten",
    "dialog:allow-open",
    "opener:allow-open-url",
];

const FORBIDDEN_BROAD_PERMISSIONS: &[&str] = &[
    "core:default",
    "core:event:default",
    "core:event:allow-emit",
    "core:event:allow-emit-to",
    "dialog:default",
    "opener:default",
];

fn is_forbidden_permission(perm: &str) -> bool {
    FORBIDDEN_BROAD_PERMISSIONS.contains(&perm)
        || perm.contains('*')
        || (perm.starts_with("core:event:")
            && !matches!(
                perm,
                "core:event:allow-listen" | "core:event:allow-unlisten"
            ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PermissionObj {
    identifier: String,
    allow: Option<Vec<Value>>,
    deny: Option<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PermissionEntry {
    Ident(String),
    Obj(PermissionObj),
}

impl PermissionEntry {
    fn id(&self) -> &str {
        match self {
            Self::Ident(s) => s,
            Self::Obj(o) => &o.identifier,
        }
    }
    fn allow(&self) -> Option<&Vec<Value>> {
        match self {
            Self::Ident(_) => None,
            Self::Obj(o) => o.allow.as_ref(),
        }
    }
    fn deny(&self) -> Option<&Vec<Value>> {
        match self {
            Self::Ident(_) => None,
            Self::Obj(o) => o.deny.as_ref(),
        }
    }
}

fn default_capability_permissions() -> Vec<PermissionEntry> {
    let raw = read_json("capabilities/default.json")["permissions"].clone();
    serde_json::from_value(raw)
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
    let body = source
        .split_once(".commands(&[")
        .and_then(|(_, rest)| rest.split_once("])"))
        .expect("build.rs 必须调用 AppManifest::new().commands(&[...])")
        .0;
    body.lines()
        .filter_map(|line| {
            line.trim()
                .trim_end_matches(',')
                .strip_prefix('"')?
                .strip_suffix('"')
                .map(str::to_owned)
        })
        .collect()
}

fn read_dir_filenames(relative: &str) -> BTreeSet<String> {
    let dir = manifest_dir().join(relative);
    std::fs::read_dir(&dir)
        .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", dir.display()))
        .map(|e| {
            e.expect("读取目录项失败")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn parse_generate_handler_commands(source: &str) -> Vec<String> {
    let body = source
        .split_once("generate_handler![")
        .and_then(|(_, rest)| rest.split_once(']'))
        .expect("lib.rs 必须调用 tauri::generate_handler![...]")
        .0;
    body.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|entry| entry.rsplit("::").next().unwrap_or(entry).to_owned())
        .collect()
}

fn parse_command_fn_names(source: &str) -> Vec<String> {
    let mut lines = source.lines();
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        if line.trim().starts_with("#[tauri::command")
            && let Some(tail) = lines
                .by_ref()
                .find_map(|l| l.trim().split_once("fn ").map(|x| x.1))
        {
            let name: String = tail
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                out.push(name);
            }
        }
    }
    out
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries =
        std::fs::read_dir(dir).unwrap_or_else(|err| panic!("读取 {} 失败：{err}", dir.display()));
    for entry in entries {
        let path = entry.expect("读取目录项失败").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn parse_commands_dir_fn_names(relative_dir: &str) -> Vec<String> {
    let dir = manifest_dir().join(relative_dir);
    let mut files = Vec::new();
    collect_rs_files(&dir, &mut files);
    files.sort();
    assert!(
        !files.is_empty(),
        "{relative_dir} 目录中未发现任何 .rs 源文件"
    );
    let mut out = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file)
            .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", file.display()));
        out.extend(parse_command_fn_names(&text));
    }
    out
}

#[test]
fn capabilities_directory_contains_only_default_json() {
    let entries: Vec<String> = read_dir_filenames("capabilities").into_iter().collect();
    assert_eq!(
        entries,
        vec!["default.json".to_owned()],
        "src-tauri/capabilities/ 仅允许存在 default.json"
    );
}

#[test]
fn default_capability_enforces_least_privilege_for_main_window() {
    for bad in [
        "core:event:allow-emit",
        "core:event:allow-emit-to",
        "core:event:default",
        "core:event:*",
        "*",
    ] {
        assert!(
            is_forbidden_permission(bad),
            "必须禁止过度事件/通配权限：{bad}"
        );
    }
    assert!(!is_forbidden_permission("core:event:allow-listen"));
    assert!(!is_forbidden_permission("core:event:allow-unlisten"));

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
        let perm = entry.id();
        assert!(
            !is_forbidden_permission(perm),
            "禁止授予宽泛或越权事件权限：{perm}"
        );
        if perm != "opener:allow-open-url" {
            assert!(
                entry.allow().is_none() && entry.deny().is_none(),
                "只有 opener:allow-open-url 需要 scope：{entry:?}"
            );
        }
    }

    let csp = read_json("tauri.conf.json")["app"]["security"]["csp"]
        .as_str()
        .expect("缺少 CSP")
        .to_owned();
    assert!(
        csp.contains("img-src 'self' attachment: http://attachment.localhost asset: data:"),
        "CSP img-src 缺少 attachment 放行：{csp}"
    );

    let opener: Vec<&PermissionEntry> = entries
        .iter()
        .filter(|e| e.id().starts_with("opener:"))
        .collect();
    assert_eq!(opener.len(), 1);
    assert_eq!(opener[0].id(), "opener:allow-open-url");
    assert_eq!(
        opener[0].allow(),
        Some(&vec![
            serde_json::json!({ "url": "https://*" }),
            serde_json::json!({ "url": "http://*" })
        ])
    );
    assert_eq!(opener[0].deny(), None);

    // capability 放行的协议集合必须覆盖终端 OSC 8 允许白名单。
    let opener_schemes: BTreeSet<String> = opener[0]
        .allow()
        .expect("opener:allow-open-url 必须显式声明 allow")
        .iter()
        .map(|item| {
            item["url"]
                .as_str()
                .expect("opener allow 须含 url")
                .strip_suffix('*')
                .expect("url scope 须以 * 结尾")
                .to_ascii_lowercase()
        })
        .collect();
    for &scheme in terminal_pty::ALLOWED_OSC8_SCHEMES {
        assert!(
            opener_schemes.contains(&scheme.to_ascii_lowercase()),
            "OSC 8 `{scheme}` 未授权"
        );
    }

    let actual: BTreeSet<String> = entries.iter().map(|e| e.id().to_owned()).collect();
    assert_eq!(actual.len(), entries.len(), "capability 条目不得重复");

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
    for (src, parsed) in [
        ("build.rs", parse_build_rs_commands(&read_text("build.rs"))),
        (
            "src/lib.rs",
            parse_generate_handler_commands(&read_text("src/lib.rs")),
        ),
        (
            "src/commands/**/*.rs",
            parse_commands_dir_fn_names("src/commands"),
        ),
    ] {
        let actual: BTreeSet<String> = parsed.iter().cloned().collect();
        assert_eq!(parsed.len(), actual.len(), "{src} 存在重复注册的命令");
        assert_eq!(actual, expected_cmds, "{src} 命令列表不一致");
    }

    let app_perms: BTreeSet<String> = default_capability_permissions()
        .into_iter()
        .map(|e| e.id().to_owned())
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

    let actual_autogen_files = read_dir_filenames("permissions/autogenerated");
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
        assert!(perm_text.contains(&format!(
            "identifier = \"{}\"",
            command_to_allow_permission(cmd)
        )));
        assert!(perm_text.contains(&format!("commands.allow = [\"{cmd}\"]")));
    }
}
