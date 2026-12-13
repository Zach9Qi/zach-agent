// release 构建在 Windows 上不弹出额外的控制台窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

fn main() {
    zach_agent_lib::run();
}
