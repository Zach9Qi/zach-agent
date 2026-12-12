//! 跨 crate 类型与 `runtime-dto` 之间的显式转换自由函数（规避 orphan rule，ADR-0029 第 1 节）。

mod provider;
mod terminal;

pub(crate) use provider::{auth_mode_from_dto, system_role_from_config};
pub(crate) use terminal::{
    resolved_shell_to_dto, shell_option_to_dto, shell_preference_from_dto,
    terminal_registry_event_to_dto, terminal_session_to_dto, terminal_snapshot_to_dto,
    terminal_stream_event_to_dto,
};
