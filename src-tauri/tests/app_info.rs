//! `app_info` 是前后端之间的 IPC 契约。前端 `src/types/app-info.ts` 按这里的字段名读取，
//! 字段改名或版本来源错位都会让界面显示错误信息，所以用测试锁住。

use serde_json::Value;
use zach_agent_lib::app_info;

#[test]
fn app_info_reports_core_version_from_agent_core() {
    let info = app_info();
    let core = agent_core::core_info();
    assert_eq!(info.core_name, core.name);
    assert_eq!(info.core_version, core.version);
}

#[test]
fn app_info_reports_shell_version_from_src_tauri_manifest() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let manifest: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
    let expected = manifest["package"]["version"].as_str().unwrap();
    assert_eq!(app_info().shell_version, expected);
}

#[test]
fn app_info_serializes_with_frontend_field_names() {
    let json = serde_json::to_value(app_info()).unwrap();
    let object = json.as_object().unwrap();
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["coreName", "coreVersion", "shellVersion"]);
    assert!(object.values().all(Value::is_string));
}
