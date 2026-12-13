use serde_json::Value;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::webview::InvokeRequest;

use crate::common::TempDir;

pub(super) fn temp_config_dir(tag: &str) -> TempDir {
    TempDir::created("ipc-contract", tag, None)
}

pub(super) fn local_origin() -> tauri::Url {
    if cfg!(any(windows, target_os = "android")) {
        "http://tauri.localhost/"
    } else {
        "tauri://localhost/"
    }
    .parse()
    .expect("本地测试 Origin 应合法")
}

pub(super) fn remote_origin() -> tauri::Url {
    "https://evil.example.com/"
        .parse()
        .expect("远端测试 Origin 应合法")
}

pub(super) fn make_invoke(cmd: &str, origin: tauri::Url, body: Value) -> InvokeRequest {
    InvokeRequest {
        cmd: cmd.to_owned(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: origin,
        body: InvokeBody::Json(body),
        headers: Default::default(),
        invoke_key: tauri::test::INVOKE_KEY.to_owned(),
    }
}
