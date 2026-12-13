#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `security-redact`：全仓唯一凭据脱敏原语与流式跨行行缓冲脱敏引擎（见 ADR-0008、ADR-0015、ADR-0020）。
//!
//! 零 `agent-core`、数据库、异步运行时与桌面壳依赖，可供存储层、模型协议层与桌面宿主壳直接复用：
//! 1. 深层 JSON 敏感键递归替换（忽略大小写与 `-`/`_` 分隔符，`null` 保持原样）；
//! 2. 混合文本中的内嵌 JSON 对象、裸/缩进 PEM 私钥块、URL `userinfo@`/敏感查询参数、
//!    固定前缀密钥（含内嵌 `.` 的 `sk-` 令牌）、`Bearer` 与内联键值对清洗；
//! 3. 泛型流式按行缓冲与跨行 PEM/未闭合敏感引号抑制状态机 [`LineRedactor`]。

mod sgr;
mod stream;
mod text;

use serde_json::Value;

pub use crate::sgr::{redact_display_text, sanitize_sgr_only, strip_ansi_sequences};
pub use crate::stream::{LineRedactor, MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER};
pub use crate::text::{
    PEM_MAX_SUPPRESS_BYTES, PEM_MAX_SUPPRESS_LINES, REDACTED_PLACEHOLDER, SecretQuote,
    pem_end_marker_end_offset, redact_url, scan_pem_line_inline, unclosed_secret_quote,
};

/// 对任意自由文本（推理摘要、错误信息、工具文本输出等）执行全量凭据脱敏。
#[must_use]
pub fn redact_text(input: &str) -> String {
    text::redact_text_with_depth(input, 0)
}

/// 原地递归脱敏 `serde_json::Value`，返回是否产生修改。
pub fn redact_json_value_in_place(value: &mut Value) -> bool {
    text::redact_json_value(value, 0)
}

/// 对工具入参等 JSON 深拷贝脱敏（敏感键整体替换、字符串值内联凭据清洗）。
#[must_use]
pub fn redact_json_value(value: &Value) -> Value {
    let mut redacted = value.clone();
    text::redact_json_value(&mut redacted, 0);
    redacted
}
