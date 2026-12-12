//! tauri.conf.json、build.rs、commands、lib.rs 与 capabilities 是运行时才生效的配置与权限边界，
//! 写错只会在用户操作时表现为权限被拒、窗口形态错位或版本号分叉，所以用契约测试锁住。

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
    "set_attachment_retention_days",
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

/// capability 中出现的插件宽权限集合：默认集把未列出的命令或无 scope 的能力一并放开。
const FORBIDDEN_BROAD_PERMISSIONS: &[&str] = &["core:default", "dialog:default", "opener:default"];

/// capability `permissions` 数组的单个条目。Tauri 允许两种形状：纯字符串标识符，
/// 以及带 scope 的 `{ identifier, allow?, deny? }` 对象；契约测试只认这两种，其余形状直接判失败，
/// 防止新形状的条目被解析时静默跳过而绕过最小授权集合检查。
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

fn parse_capability_permissions(capability: &Value) -> Result<Vec<PermissionEntry>, String> {
    capability["permissions"]
        .as_array()
        .ok_or_else(|| "capability 缺少 permissions 数组".to_owned())?
        .iter()
        .map(parse_permission_entry)
        .collect()
}

fn default_capability_permissions() -> Vec<PermissionEntry> {
    parse_capability_permissions(&read_json("capabilities/default.json"))
        .unwrap_or_else(|err| panic!("capabilities/default.json 条目形状不合契约：{err}"))
}

/// 宽权限、事件权限与通配标识符检查，字符串与对象条目一视同仁。
fn check_no_broad_permissions(entries: &[PermissionEntry]) -> Result<(), String> {
    for entry in entries {
        let id = entry.identifier.as_str();
        if FORBIDDEN_BROAD_PERMISSIONS.contains(&id) {
            return Err(format!("禁止授予 {id} 宽泛权限"));
        }
        if id.starts_with("core:event:") {
            return Err(format!(
                "事件流使用 Channel，禁止授予 core:event:* 权限：{id}"
            ));
        }
        if id.contains('*') {
            return Err(format!("禁止在 capability 中使用通配权限：{id}"));
        }
    }
    Ok(())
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
    let path = manifest_dir().join(relative);
    let text = read_text(relative);
    serde_json::from_str(&text)
        .unwrap_or_else(|err| panic!("{} 不是合法 JSON：{err}", path.display()))
}

fn command_to_allow_permission(cmd: &str) -> String {
    format!("allow-{}", cmd.replace('_', "-"))
}

/// 提取 `build.rs` 中 `.commands(&[ ... ])` 内的字符串字面量列表。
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

/// 提取 `lib.rs` 中 `tauri::generate_handler![ ... ]` 登记的命令短名列表。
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

/// 提取 `commands.rs` 中所有标注了 `#[tauri::command]` 的函数名。
fn parse_command_fn_names(source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("#[tauri::command") {
            let mut j = i + 1;
            while j < lines.len() {
                let candidate = lines[j].trim();
                if let Some(after_fn) = candidate.split_once("fn ").map(|(_, tail)| tail) {
                    let name: String = after_fn
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if !name.is_empty() {
                        out.push(name);
                    }
                    break;
                }
                j += 1;
            }
        }
        i += 1;
    }
    out
}

#[test]
fn default_capability_allows_drag_region_double_click_maximize() {
    // 自绘标题栏带 data-tauri-drag-region，双击时 Tauri 内置脚本调用的是
    // internal_toggle_maximize，而不是按钮使用的 toggle_maximize，两者权限分开授予。
    let entries = default_capability_permissions();
    let permissions: Vec<&str> = entries.iter().map(|e| e.identifier.as_str()).collect();
    assert!(
        permissions.contains(&"core:window:allow-internal-toggle-maximize"),
        "缺少 core:window:allow-internal-toggle-maximize，实际权限：{permissions:?}"
    );
}

#[test]
fn capability_entry_parser_accepts_only_string_and_scoped_object_shapes() {
    let string_entry = parse_permission_entry(&serde_json::json!("dialog:allow-open")).unwrap();
    assert_eq!(string_entry.identifier, "dialog:allow-open");
    assert_eq!(string_entry.allow, None);
    assert_eq!(string_entry.deny, None);

    let object_entry = parse_permission_entry(&serde_json::json!({
        "identifier": "opener:allow-open-url",
        "allow": [{ "url": "https://*" }],
        "deny": [{ "url": "https://evil.example/*" }]
    }))
    .unwrap();
    assert_eq!(object_entry.identifier, "opener:allow-open-url");
    assert_eq!(
        object_entry.allow,
        Some(vec![serde_json::json!({ "url": "https://*" })])
    );
    assert_eq!(
        object_entry.deny,
        Some(vec![serde_json::json!({ "url": "https://evil.example/*" })])
    );

    let bare_object = parse_permission_entry(&serde_json::json!({ "identifier": "x:y" })).unwrap();
    assert_eq!(bare_object.allow, None);
    assert_eq!(bare_object.deny, None);

    let rejected = [
        serde_json::json!(1),
        serde_json::json!(null),
        serde_json::json!(true),
        serde_json::json!(["dialog:allow-open"]),
        serde_json::json!({}),
        serde_json::json!({ "allow": [{ "url": "https://*" }] }),
        serde_json::json!({ "identifier": 1 }),
        serde_json::json!({ "identifier": "opener:allow-open-url", "allow": { "url": "https://*" } }),
        serde_json::json!({ "identifier": "opener:allow-open-url", "deny": "https://*" }),
        serde_json::json!({ "identifier": "opener:allow-open-url", "scope": [] }),
        serde_json::json!({ "identifier": "opener:allow-open-url", "allow": [], "windows": ["main"] }),
    ];
    for sample in rejected {
        assert!(
            parse_permission_entry(&sample).is_err(),
            "未知形状或多余键的条目必须判失败：{sample}"
        );
    }

    let capability = serde_json::json!({ "permissions": ["dialog:allow-open", 42] });
    assert!(
        parse_capability_permissions(&capability).is_err(),
        "permissions 数组中混入未知形状时整体解析必须失败"
    );
}

#[test]
fn broad_permission_check_covers_object_entries() {
    let object_default = parse_capability_permissions(&serde_json::json!({
        "permissions": [{ "identifier": "opener:default" }]
    }))
    .unwrap();
    assert!(
        check_no_broad_permissions(&object_default).is_err(),
        "对象形式的 opener:default 必须被判为宽权限"
    );

    for broad in [
        serde_json::json!("opener:default"),
        serde_json::json!({ "identifier": "core:default", "allow": [] }),
        serde_json::json!({ "identifier": "dialog:default" }),
        serde_json::json!({ "identifier": "core:event:allow-listen" }),
        serde_json::json!({ "identifier": "opener:allow-*", "allow": [{ "url": "https://*" }] }),
    ] {
        let entries =
            parse_capability_permissions(&serde_json::json!({ "permissions": [broad] })).unwrap();
        assert!(
            check_no_broad_permissions(&entries).is_err(),
            "宽权限检查必须覆盖：{:?}",
            entries[0]
        );
    }

    let narrow = parse_capability_permissions(&serde_json::json!({
        "permissions": ["dialog:allow-open", { "identifier": "opener:allow-open-url", "allow": [{ "url": "https://*" }] }]
    }))
    .unwrap();
    assert!(check_no_broad_permissions(&narrow).is_ok());
}

#[test]
fn opener_capability_is_scoped_to_http_and_https_urls_only() {
    let entries = default_capability_permissions();
    let opener: Vec<&PermissionEntry> = entries
        .iter()
        .filter(|e| e.identifier.starts_with("opener:"))
        .collect();
    assert_eq!(
        opener.len(),
        1,
        "opener 只允许一条 opener:allow-open-url 条目：{opener:?}"
    );
    let entry = opener[0];
    assert_eq!(entry.identifier, "opener:allow-open-url");
    assert_eq!(
        entry.allow,
        Some(vec![
            serde_json::json!({ "url": "https://*" }),
            serde_json::json!({ "url": "http://*" }),
        ]),
        "opener scope 只放行 https://* 与 http://*"
    );
    assert_eq!(entry.deny, None, "opener 条目不应声明 deny");
    assert!(
        entries.iter().all(|e| e.identifier != "opener:default"),
        "禁止授予 opener:default"
    );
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
    if let Err(err) = check_no_broad_permissions(&entries) {
        panic!("{err}；实际条目：{entries:?}");
    }
    let permissions: Vec<&str> = entries.iter().map(|e| e.identifier.as_str()).collect();

    for entry in &entries {
        let perm = entry.identifier.as_str();
        assert!(
            perm != "core:default",
            "禁止授予 core:default 宽泛权限：{permissions:?}"
        );
        assert!(
            perm != "dialog:default",
            "禁止授予 dialog:default 宽泛权限，仅允许 dialog:allow-open：{permissions:?}"
        );
        assert!(
            perm != "opener:default",
            "禁止授予 opener:default 宽泛权限，仅允许带 scope 的 opener:allow-open-url：{permissions:?}"
        );
        assert!(
            !perm.starts_with("core:event:"),
            "事件流使用 Channel，禁止授予 core:event:* 权限：{perm}"
        );
        assert!(
            !perm.contains('*'),
            "禁止在 capability 中使用通配权限：{perm}"
        );
        if perm != "opener:allow-open-url" {
            assert!(
                entry.allow.is_none() && entry.deny.is_none(),
                "只有 opener:allow-open-url 需要 scope，其余条目不得携带 allow/deny：{entry:?}"
            );
        }
    }

    let actual: BTreeSet<String> = permissions.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        actual.len(),
        permissions.len(),
        "capability 条目不得重复：{permissions:?}"
    );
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
fn build_rs_commands_lib_and_capabilities_are_in_sync() {
    let expected_cmds: BTreeSet<String> =
        EXPECTED_COMMANDS.iter().map(|s| (*s).to_owned()).collect();

    let build_cmds: BTreeSet<String> = parse_build_rs_commands(&read_text("build.rs"))
        .into_iter()
        .collect();
    assert_eq!(
        build_cmds,
        expected_cmds,
        "build.rs AppManifest::commands 必须与预期 {} 个命令完全一致",
        EXPECTED_COMMANDS.len()
    );

    let lib_src = read_text("src/lib.rs");
    assert!(
        lib_src.contains("tauri_plugin_dialog::init()"),
        "src/lib.rs 必须在 Builder 上注册 .plugin(tauri_plugin_dialog::init())"
    );
    assert!(
        lib_src.contains("tauri_plugin_opener::init()"),
        "src/lib.rs 必须在 Builder 上注册 .plugin(tauri_plugin_opener::init())"
    );
    assert!(
        lib_src.contains(".on_navigation(is_app_navigation)"),
        "src/lib.rs 主窗口必须绑定 .on_navigation(is_app_navigation) 拦截外部导航"
    );
    assert!(
        lib_src.contains("NewWindowResponse::Deny"),
        "src/lib.rs 主窗口必须通过 on_new_window 拒绝新窗口请求"
    );
    assert!(
        lib_src.contains("RunEvent::Exit") && lib_src.contains("shutdown_terminals"),
        "src/lib.rs 必须在 RunEvent::Exit 中显式调用 shutdown_terminals 回收全部 PTY 进程树（ADR-0026）"
    );
    let handler_cmds: BTreeSet<String> = parse_generate_handler_commands(&lib_src)
        .into_iter()
        .collect();
    assert_eq!(
        handler_cmds,
        expected_cmds,
        "lib.rs generate_handler! 必须与预期 {} 个命令完全一致",
        EXPECTED_COMMANDS.len()
    );

    let defined_cmds: BTreeSet<String> = parse_command_fn_names(&read_text("src/commands.rs"))
        .into_iter()
        .collect();
    assert_eq!(
        defined_cmds,
        expected_cmds,
        "src/commands.rs 中的 #[tauri::command] 定义必须与预期 {} 个命令完全一致",
        EXPECTED_COMMANDS.len()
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
        "capabilities/default.json 中的应用命令权限必须与 build.rs 一一对应"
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
        actual_autogen_files,
        expected_autogen_files,
        "permissions/autogenerated/*.toml 必须与预期 {} 个命令完全一致",
        EXPECTED_COMMANDS.len()
    );
    for cmd in &expected_cmds {
        let perm_text = read_text(&format!("permissions/autogenerated/{cmd}.toml"));
        let allow_id = command_to_allow_permission(cmd);
        assert!(
            perm_text.contains(&format!("identifier = \"{allow_id}\"")),
            "permissions/autogenerated/{cmd}.toml 缺少 {allow_id}"
        );
        assert!(
            perm_text.contains(&format!("commands.allow = [\"{cmd}\"]")),
            "permissions/autogenerated/{cmd}.toml 缺少 commands.allow = [\"{cmd}\"]"
        );
    }
}

#[test]
fn tauri_conf_does_not_override_shell_version() {
    // 壳层版本唯一来源是 src-tauri/Cargo.toml（ADR-0002），app_info 也从那里读。
    // tauri.conf.json 一旦声明 version，安装包版本就会与界面显示的版本分叉。
    let conf = read_json("tauri.conf.json");
    assert!(
        conf.get("version").is_none(),
        "tauri.conf.json 不应声明 version，实际为 {:?}",
        conf.get("version")
    );
}

#[test]
fn tauri_conf_main_window_uses_manual_frameless_creation() {
    // ADR-0010 第 5 节：主窗口声明 create: false 与 decorations: false，
    // 由 lib.rs .setup 用 WebviewWindowBuilder::from_config 跨平台构建。
    let conf = read_json("tauri.conf.json");
    let windows = conf["app"]["windows"]
        .as_array()
        .expect("tauri.conf.json 缺少 app.windows");
    assert_eq!(windows.len(), 1, "tauri.conf.json 应仅声明唯一主窗口");
    let main = &windows[0];
    assert_eq!(main["label"].as_str(), Some("main"));
    assert_eq!(
        main["create"].as_bool(),
        Some(false),
        "主窗口必须声明 create: false 以便在 setup 中按平台构造"
    );
    assert_eq!(
        main["decorations"].as_bool(),
        Some(false),
        "主窗口基础配置应保持 decorations: false"
    );
    assert_eq!(
        main["width"].as_u64(),
        Some(1400),
        "主窗口默认宽度应为 1400px（满足 >= 1320px 舒适三栏）"
    );
    assert_eq!(
        main["height"].as_u64(),
        Some(860),
        "主窗口默认高度应为 860px"
    );
    assert_eq!(main["minWidth"].as_u64(), Some(880));
    assert_eq!(main["minHeight"].as_u64(), Some(560));
}

fn parse_hex_color(hex: &str) -> tauri::window::Color {
    let raw = hex
        .strip_prefix('#')
        .unwrap_or_else(|| panic!("非法十六进制颜色：{hex}"));
    assert_eq!(raw.len(), 6, "期望 6 位十六进制颜色：{hex}");
    let r = u8::from_str_radix(&raw[0..2], 16).expect("R 通道十六进制解析失败");
    let g = u8::from_str_radix(&raw[2..4], 16).expect("G 通道十六进制解析失败");
    let b = u8::from_str_radix(&raw[4..6], 16).expect("B 通道十六进制解析失败");
    tauri::window::Color(r, g, b, 0xFF)
}

fn extract_surface_sidebar_after(css: &str, selector: &str) -> String {
    let start = css
        .find(selector)
        .unwrap_or_else(|| panic!("src/styles.css 缺少选择器 `{selector}`"));
    let body_start = start + selector.len();
    let rest = &css[body_start..];
    let block_end = rest
        .find('}')
        .unwrap_or_else(|| panic!("`{selector}` 块缺少闭合花括号"));
    let block = &rest[..block_end];
    let var_pos = block
        .find("--surface-sidebar:")
        .unwrap_or_else(|| panic!("`{selector}` 块内缺少 `--surface-sidebar`"));
    let value_tail = &block[var_pos + "--surface-sidebar:".len()..];
    let end = value_tail
        .find(';')
        .expect("`--surface-sidebar` 声明缺少分号");
    value_tail[..end].trim().to_owned()
}

#[test]
fn main_window_shell_background_matches_styles_css_tokens_and_clamps_to_work_area() {
    // 防止 Rust 启动期窗口底色与 src/styles.css 亮/暗 --surface-sidebar 漂移，
    // 确保 Win32 WM_ERASEBKGND 与 WebView2 默认背景在快速拖拽缩放时与统一外框同色。
    let css_path = manifest_dir()
        .parent()
        .expect("src-tauri 应位于仓库根目录下")
        .join("src")
        .join("styles.css");
    let css = std::fs::read_to_string(&css_path)
        .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", css_path.display()));
    let light_hex = extract_surface_sidebar_after(&css, ":root {");
    let dark_hex = extract_surface_sidebar_after(&css, ":root[data-theme=\"dark\"] {");

    assert_eq!(
        zach_agent_lib::shell_background_for_theme(tauri::Theme::Light),
        parse_hex_color(&light_hex),
        "亮色初始窗口底色必须与 src/styles.css --surface-sidebar ({light_hex}) 一致"
    );
    assert_eq!(
        zach_agent_lib::shell_background_for_theme(tauri::Theme::Dark),
        parse_hex_color(&dark_hex),
        "暗色初始窗口底色必须与 src/styles.css --surface-sidebar ({dark_hex}) 一致"
    );

    let lib_src = read_text("src/lib.rs");
    assert!(
        lib_src.contains(".background_color(LIGHT_SHELL_BACKGROUND)"),
        "src/lib.rs 主窗口构造必须显式设置初始 background_color"
    );
    assert!(
        lib_src.contains("shell_background_for_theme(theme)")
            && lib_src.contains("window.set_background_color(Some(initial_bg))"),
        "src/lib.rs 主窗口构造后必须按系统主题收敛底色"
    );
    let min_size_pos = lib_src
        .find("window.set_min_size(")
        .expect("src/lib.rs 主窗口在工作区小于最小尺寸时必须先调用 window.set_min_size");
    let set_size_pos = lib_src
        .find("window.set_size(")
        .expect("src/lib.rs 主窗口必须调用 window.set_size");
    assert!(
        lib_src.contains("plan_initial_window_geometry")
            && min_size_pos < set_size_pos
            && lib_src.contains("window.set_position("),
        "src/lib.rs 主窗口显窗前必须通过 plan_initial_window_geometry 规划尺寸，先放宽 min_size 再 set_size 并于工作区内居中"
    );
    assert!(
        lib_src.contains(".visible(false)") && lib_src.contains("window.show()?"),
        "src/lib.rs 主窗口构造须先隐藏收敛底色与尺寸后再 show，防深色冷启动闪亮或顶出任务栏"
    );
}

#[test]
fn list_models_normalization_contract_aligns_with_host_validate_model() {
    // 跨层门禁（ADR-0013 gate_gap）：三协议 list_models 归一化常量与输出必能直接通过宿主 validate_model / validate_model_list。
    assert_eq!(
        provider_anthropic::MAX_MODEL_ID_CHARS,
        agent_runtime::MAX_MODEL_ID_CHARS
    );
    assert_eq!(
        provider_openai_chat::MAX_MODEL_ID_CHARS,
        agent_runtime::MAX_MODEL_ID_CHARS
    );
    assert_eq!(
        provider_openai_responses::MAX_MODEL_ID_CHARS,
        agent_runtime::MAX_MODEL_ID_CHARS
    );

    let exact_max = "m".repeat(agent_runtime::MAX_MODEL_ID_CHARS);
    let over_max = "m".repeat(agent_runtime::MAX_MODEL_ID_CHARS + 1);
    let samples = [
        "  claude-sonnet-4-5  ",
        "gpt-5",
        "deepseek/deepseek-r1:free",
        "org/model_v2.1-beta",
        exact_max.as_str(),
        over_max.as_str(),
        "",
        "   ",
        "bad\nmodel",
        "bad\tmodel",
        "bad\0model",
    ];

    let mut normalized_all = Vec::new();
    for raw in samples {
        let a = provider_anthropic::normalize_model_id(raw);
        let c = provider_openai_chat::normalize_model_id(raw);
        let r = provider_openai_responses::normalize_model_id(raw);
        assert_eq!(a, c, "Anthropic 与 OpenAI Chat 归一化口径不一致：{raw:?}");
        assert_eq!(
            a, r,
            "Anthropic 与 OpenAI Responses 归一化口径不一致：{raw:?}"
        );
        if let Some(model) = a {
            let validated = agent_runtime::validate_model(&model)
                .expect("任意 list_models 输出项必须通过宿主 validate_model");
            assert_eq!(validated, model);
            normalized_all.push(model);
        } else {
            assert!(
                agent_runtime::validate_model(raw).is_err(),
                "被 list_models 过滤的样本同样应被 validate_model 拒绝：{raw:?}"
            );
        }
    }
    let validated_list = agent_runtime::validate_model_list(&normalized_all)
        .expect("list_models 输出集合必须直接通过 validate_model_list");
    assert_eq!(validated_list, normalized_all);
}

#[test]
fn all_three_provider_crates_enforce_list_models_safety_test_matrix() {
    // 门禁缺口修复（T-024 gate_gap）：机械核验三协议 crate 的 list_models 集成测试齐备 4 类必测安全边界。
    let repo_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src-tauri 必须位于仓库根目录下")
        .to_path_buf();
    let common_path = repo_root
        .join("crates")
        .join("provider-common")
        .join("tests")
        .join("list_models.rs");
    let common_content = std::fs::read_to_string(&common_path)
        .unwrap_or_else(|err| panic!("无法读取 {}：{err}", common_path.display()));
    for needle in [
        "fn rejects_oversized_content_length_and_chunked_stream(",
        "fn bounds_error_body_to_4kb_and_redacts_secret_on_non_json_401(",
        "fn retries_transient_error_and_aborts_when_retry_after_exceeds_deadline(",
        "fn honors_pre_cancel_inflight_cancel_and_page_timeout(",
    ] {
        assert!(
            common_content.contains(needle),
            "provider-common/tests/list_models.rs 缺少必需安全矩阵测试 `{needle}`"
        );
    }

    for (crate_name, shared_fn) in [
        ("provider-anthropic", "fetch_get_bounded_with_retry"),
        ("provider-openai-chat", "fetch_openai_models"),
        ("provider-openai-responses", "fetch_openai_models"),
    ] {
        let lib_path = repo_root
            .join("crates")
            .join(crate_name)
            .join("src")
            .join("lib.rs");
        let lib_content = std::fs::read_to_string(&lib_path)
            .unwrap_or_else(|err| panic!("无法读取 {}：{err}", lib_path.display()));
        assert!(
            lib_content.contains(shared_fn),
            "{crate_name}/src/lib.rs 必须复用 provider-common::{shared_fn}"
        );
    }
}

#[test]
fn osc8_hyperlink_whitelist_is_disabled_by_default_and_subset_of_opener_capability_schemes() {
    // ADR-0026 第 3 节 / T-089：OSC 8 超链接默认关闭；即便开启，允许的协议也必须严格是
    // capabilities/default.json 中 opener:allow-open-url 授权协议的子集，严禁 file:// 与 javascript:。
    assert!(
        !terminal_pty::SanitizerConfig::default().allow_osc8_hyperlinks,
        "SanitizerConfig 默认必须关闭 OSC 8 超链接"
    );

    let entries = default_capability_permissions();
    let opener = entries
        .iter()
        .find(|e| e.identifier == "opener:allow-open-url")
        .expect("capabilities/default.json 缺少 opener:allow-open-url");
    let opener_schemes: BTreeSet<String> = opener
        .allow
        .as_ref()
        .expect("opener:allow-open-url 必须显式声明 allow scope")
        .iter()
        .map(|item| {
            let pattern = item["url"]
                .as_str()
                .expect("opener allow 条目必须包含字符串 url 字段");
            let prefix = pattern
                .strip_suffix('*')
                .expect("opener url scope 应以通配符 * 结尾");
            prefix.to_ascii_lowercase()
        })
        .collect();
    assert!(!opener_schemes.is_empty(), "opener 授权协议集合不应为空");

    assert!(
        !terminal_pty::ALLOWED_OSC8_SCHEMES.is_empty(),
        "ALLOWED_OSC8_SCHEMES 不应为空"
    );
    for &scheme in terminal_pty::ALLOWED_OSC8_SCHEMES {
        let lower = scheme.to_ascii_lowercase();
        assert!(
            opener_schemes.contains(&lower),
            "OSC 8 白名单协议 `{scheme}` 未在 capabilities/default.json opener:allow-open-url 中授权（已授权：{opener_schemes:?}）"
        );
    }
    for forbidden in ["file://", "javascript:", "data:", "ms-msdt:"] {
        assert!(
            !terminal_pty::ALLOWED_OSC8_SCHEMES
                .iter()
                .any(|s| s.eq_ignore_ascii_case(forbidden)),
            "OSC 8 白名单严禁包含 `{forbidden}`"
        );
    }

    // 运行期二次验证：默认过滤一切 OSC 8；开启后放行 https:// 且拦截 file:// 与 javascript:。
    let mut default_sanitizer =
        terminal_pty::OutputSanitizer::new(terminal_pty::SanitizerConfig::default());
    let default_out: Vec<u8> = default_sanitizer
        .feed(b"\x1b]8;;https://example.com\x07link\x1b]8;;\x07")
        .into_iter()
        .flat_map(|a| match a {
            terminal_pty::SanitizedAction::Display(b) => b,
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(default_out, b"link", "默认配置必须剥离所有 OSC 8 超链接");

    let mut osc8_sanitizer = terminal_pty::OutputSanitizer::new(terminal_pty::SanitizerConfig {
        allow_osc8_hyperlinks: true,
    });
    let mixed_out: Vec<u8> = osc8_sanitizer
        .feed(
            b"\x1b]8;;file:///etc/passwd\x07bad1\x1b]8;;\x07\x1b]8;;javascript:alert(1)\x07bad2\x1b]8;;\x07\x1b]8;;https://example.com\x07ok\x1b]8;;\x07",
        )
        .into_iter()
        .flat_map(|a| match a {
            terminal_pty::SanitizedAction::Display(b) => b,
            _ => Vec::new(),
        })
        .collect();
    let mixed_text = String::from_utf8(mixed_out).expect("UTF-8");
    assert!(
        !mixed_text.contains("file://"),
        "必须拦截 file:// OSC 8：{mixed_text:?}"
    );
    assert!(
        !mixed_text.contains("javascript:"),
        "必须拦截 javascript: OSC 8：{mixed_text:?}"
    );
    assert!(
        mixed_text.contains("https://example.com"),
        "应放行 https:// OSC 8：{mixed_text:?}"
    );
}

fn scan_tauri_command_boundary_violations(source: &str) -> Vec<String> {
    use super::common::rust_lexer::{code_tokens, matching_close_pairs};

    let toks = code_tokens(source);
    let mut violations = Vec::new();
    let mut i = 0;
    while i + 1 < toks.len() {
        if toks[i].1 == "#" && toks[i + 1].1 == "[" {
            let attr_close = matching_close_pairs(&toks, i + 1);
            let body: Vec<&str> = toks[(i + 2)..attr_close.min(toks.len())]
                .iter()
                .map(|(_, t)| t.as_str())
                .collect();
            let path = body.strip_prefix(&["::"]).unwrap_or(&body);
            let is_cmd = path == ["command"]
                || path == ["tauri", "::", "command"]
                || path.starts_with(&["command", "("])
                || path.starts_with(&["tauri", "::", "command", "("]);
            if is_cmd {
                let mut fn_idx = attr_close + 1;
                while fn_idx + 2 < toks.len() && toks[fn_idx].1 != "fn" {
                    fn_idx += 1;
                }
                if fn_idx + 2 < toks.len() && toks[fn_idx].1 == "fn" {
                    let fn_name = &toks[fn_idx + 1].1;
                    let mut paren = fn_idx + 2;
                    while paren < toks.len() && toks[paren].1 != "(" {
                        paren += 1;
                    }
                    if paren < toks.len() {
                        let close_paren = matching_close_pairs(&toks, paren);
                        let mut depth = 0usize;
                        let mut param_start = paren + 1;
                        let mut ranges = Vec::new();
                        for (offset, tok) in toks[(paren + 1)..close_paren].iter().enumerate() {
                            let idx = paren + 1 + offset;
                            match tok.1.as_str() {
                                "<" | "(" | "[" | "{" => depth += 1,
                                ">" | ")" | "]" | "}" => depth = depth.saturating_sub(1),
                                "," if depth == 0 => {
                                    if param_start < idx {
                                        ranges.push(param_start..idx);
                                    }
                                    param_start = idx + 1;
                                }
                                _ => {}
                            }
                        }
                        if param_start < close_paren {
                            ranges.push(param_start..close_paren);
                        }
                        for range in ranges {
                            let param = &toks[range];
                            let Some(colon) = param.iter().position(|(_, t)| t == ":") else {
                                continue;
                            };
                            let pname = param[0].1.as_str();
                            let ty: Vec<&str> = param[(colon + 1)..]
                                .iter()
                                .map(|(_, t)| t.as_str())
                                .collect();
                            let ty_head = ty
                                .iter()
                                .take_while(|t| **t != "<")
                                .copied()
                                .collect::<Vec<_>>();
                            let last_head = ty_head.last().copied().unwrap_or("");
                            if matches!(
                                last_head,
                                "State" | "AppHandle" | "Window" | "WebviewWindow"
                            ) {
                                continue;
                            }
                            if last_head == "Channel" {
                                if !pname.starts_with("on_") {
                                    violations.push(format!(
                                        "{fn_name}: Channel 参数 `{pname}` 必须以 `on_` 命名"
                                    ));
                                }
                                continue;
                            }
                            if pname != "input" || !last_head.ends_with("Input") {
                                violations.push(format!(
                                    "{fn_name}: 带参命令禁止零散入参 `{pname}: {}`，必须收敛为 `input: *Input`",
                                    ty.join("")
                                ));
                            }
                        }
                    }
                }
            }
            i = attr_close + 1;
        } else {
            i += 1;
        }
    }
    violations
}

#[test]
fn tauri_commands_enforce_input_struct_and_src_tauri_avoids_workspace_sandbox() {
    let bad = "\
#[tauri::command]
pub fn bad_loose_path(state: State<'_, ChatRuntime>, path: String, days: u32) {}
#[tauri::command]
pub fn bad_channel(state: State<'_, ChatRuntime>, sink: Channel<Foo>) {}
";
    let bad_hits = scan_tauri_command_boundary_violations(bad);
    assert_eq!(
        bad_hits.len(),
        3,
        "负向样例应拦住全部 3 处非 *Input/非 on_* Channel 参数，实际={bad_hits:?}"
    );

    let ok = "\
#[tauri::command]
pub async fn pick_image_files<R: Runtime>(app: AppHandle<R>, input: PickImageFilesInput) {}
#[tauri::command]
pub async fn watch_image_drops(state: State<'_, ImageDropSubscription>, on_drop: Channel<ImageDropEventDto>) {}
";
    let ok_hits = scan_tauri_command_boundary_violations(ok);
    assert!(ok_hits.is_empty(), "正向样例不应误报：{ok_hits:?}");

    let cmd_hits = scan_tauri_command_boundary_violations(&read_text("src/commands.rs"));
    assert!(
        cmd_hits.is_empty(),
        "src/commands.rs 带参命令必须统一收口为 `input: *Input`（流式通道为 `on_*: Channel<...>`）：{cmd_hits:#?}"
    );

    let cargo_toml = read_text("Cargo.toml");
    assert!(
        !cargo_toml.contains("workspace-sandbox") && !cargo_toml.contains("workspace_sandbox"),
        "src-tauri/Cargo.toml 严禁直接引入 workspace-sandbox，路径边界必须留在 agent-runtime"
    );
}
