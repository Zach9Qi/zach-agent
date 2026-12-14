//! IPC 入口层：只做参数绑定、通道适配与委托无头运行时，业务逻辑留在 `agent-core` 与 `agent-runtime`。
// Tauri 2 `#[tauri::command]` 宏对异步 `Result` 命令生成的展开代码会触发 `let_underscore_must_use`；
// 本目录仅含薄命令委托，不含业务逻辑。
#![allow(clippy::let_underscore_must_use)]

pub(crate) mod chat;
pub(crate) mod policy;
pub(crate) mod prompts;
pub(crate) mod providers;
pub(crate) mod terminal;

use std::fmt;

use agent_runtime::{
    AppInfo, ChatStreamEnvelope, StreamSink, TerminalRegistryEventDto, TerminalRegistrySink,
    TerminalStreamEventDto, TerminalStreamSink,
};
use tauri::ipc::Channel;

/// 将 Tauri `Channel<ChatStreamEnvelope>` 适配为无头 [`StreamSink`] 的桌面薄桥接。
pub struct TauriChannelSink(Channel<ChatStreamEnvelope>);

impl TauriChannelSink {
    #[must_use]
    pub const fn new(channel: Channel<ChatStreamEnvelope>) -> Self {
        Self(channel)
    }
}

impl fmt::Debug for TauriChannelSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriChannelSink").finish_non_exhaustive()
    }
}

impl StreamSink for TauriChannelSink {
    fn send(&self, envelope: ChatStreamEnvelope) -> Result<(), String> {
        self.0.send(envelope).map_err(|err| err.to_string())
    }
}

/// 将 Tauri `Channel<TerminalStreamEventDto>` 适配为无头 [`TerminalStreamSink`] 的桌面薄桥接。
pub struct TauriTerminalStreamSink(Channel<TerminalStreamEventDto>);

impl TauriTerminalStreamSink {
    #[must_use]
    pub const fn new(channel: Channel<TerminalStreamEventDto>) -> Self {
        Self(channel)
    }
}

impl fmt::Debug for TauriTerminalStreamSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriTerminalStreamSink")
            .finish_non_exhaustive()
    }
}

impl TerminalStreamSink for TauriTerminalStreamSink {
    fn send(&self, event: TerminalStreamEventDto) -> Result<(), String> {
        self.0.send(event).map_err(|err| err.to_string())
    }
}

/// 将 Tauri `Channel<TerminalRegistryEventDto>` 适配为无头 [`TerminalRegistrySink`] 的桌面薄桥接。
pub struct TauriTerminalRegistrySink(Channel<TerminalRegistryEventDto>);

impl TauriTerminalRegistrySink {
    #[must_use]
    pub const fn new(channel: Channel<TerminalRegistryEventDto>) -> Self {
        Self(channel)
    }
}

impl fmt::Debug for TauriTerminalRegistrySink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriTerminalRegistrySink")
            .finish_non_exhaustive()
    }
}

impl TerminalRegistrySink for TauriTerminalRegistrySink {
    fn send(&self, event: TerminalRegistryEventDto) -> Result<(), String> {
        self.0.send(event).map_err(|err| err.to_string())
    }
}

/// 读取内核与桌面壳的版本。纯读取、无副作用，权限见 `capabilities/default.json`。
#[tauri::command]
#[must_use]
pub fn app_info() -> AppInfo {
    let core = agent_core::core_info();
    AppInfo {
        core_name: core.name.to_owned(),
        core_version: core.version.to_owned(),
        shell_version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}
