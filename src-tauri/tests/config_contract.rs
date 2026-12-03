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
    "set_model_reasoning_effort",
    "set_max_steps",
    "sync_provider_models",
    "get_security_policy",
    "save_security_policy",
    "send_message",
    "cancel_run",
    "list_sessions",
    "get_session_detail",
    "rename_session",
    "delete_session",
    "set_session_workspace",
    "resolve_approval",
];

const EXPECTED_WINDOW_PERMISSIONS: &[&str] = &[
    "core:window:allow-start-dragging",
    "core:window:allow-minimize",
    "core:window:allow-toggle-maximize",
    "core:window:allow-internal-toggle-maximize",
    "core:window:allow-close",
];

const EXPECTED_PLUGIN_PERMISSIONS: &[&str] = &["dialog:allow-open"];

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
    let capability = read_json("capabilities/default.json");
    let permissions: Vec<&str> = capability["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        permissions.contains(&"core:window:allow-internal-toggle-maximize"),
        "缺少 core:window:allow-internal-toggle-maximize，实际权限：{permissions:?}"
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

    let permissions: Vec<&str> = capability["permissions"]
        .as_array()
        .expect("capabilities/default.json 缺少 permissions 数组")
        .iter()
        .filter_map(Value::as_str)
        .collect();

    for perm in &permissions {
        assert!(
            *perm != "core:default",
            "禁止授予 core:default 宽泛权限：{permissions:?}"
        );
        assert!(
            *perm != "dialog:default",
            "禁止授予 dialog:default 宽泛权限，仅允许 dialog:allow-open：{permissions:?}"
        );
        assert!(
            !perm.starts_with("core:event:"),
            "事件流使用 Channel，禁止授予 core:event:* 权限：{perm}"
        );
        assert!(
            !perm.contains('*'),
            "禁止在 capability 中使用通配权限：{perm}"
        );
    }

    let actual: BTreeSet<String> = permissions.iter().map(|s| (*s).to_owned()).collect();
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
        build_cmds, expected_cmds,
        "build.rs AppManifest::commands 必须与预期 18 个命令完全一致"
    );

    let lib_src = read_text("src/lib.rs");
    assert!(
        lib_src.contains("tauri_plugin_dialog::init()"),
        "src/lib.rs 必须在 Builder 上注册 .plugin(tauri_plugin_dialog::init())"
    );
    let handler_cmds: BTreeSet<String> = parse_generate_handler_commands(&lib_src)
        .into_iter()
        .collect();
    assert_eq!(
        handler_cmds, expected_cmds,
        "lib.rs generate_handler! 必须与预期 18 个命令完全一致"
    );

    let defined_cmds: BTreeSet<String> = parse_command_fn_names(&read_text("src/commands.rs"))
        .into_iter()
        .collect();
    assert_eq!(
        defined_cmds, expected_cmds,
        "src/commands.rs 中的 #[tauri::command] 定义必须与预期 18 个命令完全一致"
    );

    let capability = read_json("capabilities/default.json");
    let app_perms: BTreeSet<String> = capability["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|p| p.starts_with("allow-"))
        .map(str::to_owned)
        .collect();
    let expected_app_perms: BTreeSet<String> = expected_cmds
        .iter()
        .map(|c| command_to_allow_permission(c))
        .collect();
    assert_eq!(
        app_perms, expected_app_perms,
        "capabilities/default.json 中的应用命令权限必须与 build.rs 一一对应"
    );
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
}

#[test]
fn list_models_normalization_contract_aligns_with_host_validate_model() {
    // 跨层门禁（ADR-0013 gate_gap）：三协议 list_models 归一化常量与输出必能直接通过宿主 validate_model / validate_model_list。
    assert_eq!(
        provider_anthropic::MAX_MODEL_ID_CHARS,
        zach_agent_lib::MAX_MODEL_ID_CHARS
    );
    assert_eq!(
        provider_openai_chat::MAX_MODEL_ID_CHARS,
        zach_agent_lib::MAX_MODEL_ID_CHARS
    );
    assert_eq!(
        provider_openai_responses::MAX_MODEL_ID_CHARS,
        zach_agent_lib::MAX_MODEL_ID_CHARS
    );

    let exact_max = "m".repeat(zach_agent_lib::MAX_MODEL_ID_CHARS);
    let over_max = "m".repeat(zach_agent_lib::MAX_MODEL_ID_CHARS + 1);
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
            let validated = zach_agent_lib::validate_model(&model)
                .expect("任意 list_models 输出项必须通过宿主 validate_model");
            assert_eq!(validated, model);
            normalized_all.push(model);
        } else {
            assert!(
                zach_agent_lib::validate_model(raw).is_err(),
                "被 list_models 过滤的样本同样应被 validate_model 拒绝：{raw:?}"
            );
        }
    }
    let validated_list = zach_agent_lib::validate_model_list(&normalized_all)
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
    let crates = [
        "provider-anthropic",
        "provider-openai-chat",
        "provider-openai-responses",
    ];
    let required_tests = [
        "fn list_models_rejects_oversized_content_length_and_chunked_stream(",
        "fn list_models_bounds_error_body_and_redacts_secret(",
        "fn list_models_retries_transient_error_and_aborts_on_retry_after_exceeding_deadline(",
        "fn list_models_cancels_mid_flight_without_hanging(",
    ];

    for crate_name in crates {
        let path = repo_root
            .join("crates")
            .join(crate_name)
            .join("tests")
            .join("list_models.rs");
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("无法读取 {}：{err}", path.display()));
        for needle in required_tests {
            assert!(
                content.contains(needle),
                "{crate_name}/tests/list_models.rs 缺少必需安全矩阵测试 `{needle}`"
            );
        }
    }
}
