//! 模型上下文窗口解析表重导出（唯一实现已下沉至 `agent_core::context_budget`，见 ADR-0025 第 1 节）。

#[cfg(test)]
use agent_core::ProtocolKind;

pub use agent_core::{
    DEFAULT_CONTEXT_WINDOW_TOKENS, resolve_effective_context_window, resolve_model_context_window,
};

#[cfg(test)]
#[path = "tests/window.rs"]
mod tests;
