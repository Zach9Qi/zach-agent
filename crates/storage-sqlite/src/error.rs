//! 底层错误到 `CoreError` 的映射。
//!
//! 只拼接上下文与 SQLite/serde 的错误描述，二者都不回显写入的参数值，避免密钥进入日志。

use agent_core::CoreError;

pub(crate) fn storage(message: impl Into<String>) -> CoreError {
    CoreError::Storage {
        message: message.into(),
    }
}

pub(crate) fn invalid_input(message: impl Into<String>) -> CoreError {
    CoreError::InvalidInput {
        message: message.into(),
    }
}

pub(crate) fn sqlite_err(context: &'static str) -> impl FnOnce(rusqlite::Error) -> CoreError {
    move |err| storage(format!("{context}: {err}"))
}

pub(crate) fn json_err(context: &'static str) -> impl FnOnce(serde_json::Error) -> CoreError {
    move |err| storage(format!("{context}: {err}"))
}
