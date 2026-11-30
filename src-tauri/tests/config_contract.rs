//! tauri.conf.json 与 capabilities 是运行时才生效的配置，编译期不会报错，
//! 写错只会在用户操作时表现为权限被拒或版本号错位，所以用测试锁住关键约定。

use serde_json::Value;

fn read_json(relative: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("读取 {} 失败：{err}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|err| panic!("{} 不是合法 JSON：{err}", path.display()))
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
