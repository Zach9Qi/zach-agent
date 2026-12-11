//! T-012 / T-018（ADR-0010 / ADR-0011）IPC 契约测试与真实 `RuntimeAuthority` ACL 正/负向测试。
//!
//! 锁住全部应用命令的 JSON 入参键名、DTO `camelCase` 字段与 `deny_unknown_fields`、
//! 双端黄金 DTO 契约、`SessionDetailDto` 安全投影零残留、`ChatStreamEnvelope` 事件标签与 `IpcErrorCode` 枚举、
//! 二次脱敏规则，以及 `tauri::test::mock_builder` + `generate_context!()` 下的最小授权边界。

mod acl;
mod compaction_golden;
mod dto_wire;
mod golden_domains;
mod model_progress;
mod session_projection;
mod session_trace_golden;
mod step_alignment;
mod stream_projection;
mod support;
mod terminal_golden;
