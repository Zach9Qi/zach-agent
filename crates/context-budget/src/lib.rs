#![forbid(unsafe_code)]
//! zach-agent 基础上下文预算插件（实现 `agent_core::Context` SPI）。
//!
//! 在不修改持久化存储历史的前提下，按模型上下文窗口对传给模型适配器的消息序列
//! 执行离线确定性 Token 估算、协议不变量预处理、两级裁剪（旧轮次 -> 末轮旧原子工具组）
//! 与 UTF-8 安全内容截断，保证三协议结构合法且工具调用配对完整。

mod budget;
mod estimate;
mod prune;
mod window;

use agent_core::{BoxFuture, Context, ContextInput, CoreError, PreparedContext};

pub use budget::{
    ContextBudgetConfig, DEFAULT_MAX_RESERVE_PERCENT, DEFAULT_OUTPUT_RESERVE_TOKENS,
    DEFAULT_SAFETY_MARGIN_TOKENS, MAX_ALLOWED_RESERVE_PERCENT, compute_input_budget,
    effective_output_tokens,
};
pub use estimate::{
    BLOCK_OVERHEAD_TOKENS, IMAGE_TOKEN_ESTIMATE, MESSAGE_OVERHEAD_TOKENS, OPAQUE_OVERHEAD_TOKENS,
    REQUEST_OVERHEAD_TOKENS, SYSTEM_OVERHEAD_TOKENS, THINKING_OVERHEAD_TOKENS,
    TOOL_DEF_OVERHEAD_TOKENS, TOOL_RESULT_OVERHEAD_TOKENS, TOOL_USE_OVERHEAD_TOKENS,
    estimate_message_tokens, estimate_request_tokens, estimate_text_tokens,
};
pub use prune::{COMPACT_TRUNCATION_NOTICE, TRUNCATION_NOTICE};
pub use window::{
    DEFAULT_CONTEXT_WINDOW_TOKENS, resolve_effective_context_window, resolve_model_context_window,
};

/// 实现 `agent_core::Context` SPI 的确定性上下文预算裁剪插件。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContextBudgetPlugin {
    config: ContextBudgetConfig,
}

impl ContextBudgetPlugin {
    /// 使用指定预算配置构造插件实例。
    #[must_use]
    pub const fn new(config: ContextBudgetConfig) -> Self {
        Self { config }
    }

    /// 返回当前生效的预算配置引用。
    #[must_use]
    pub const fn config(&self) -> &ContextBudgetConfig {
        &self.config
    }

    /// 同步执行上下文准备与裁剪（供无异步场景与单测直接复用）。
    pub fn prepare_sync(&self, input: ContextInput) -> Result<PreparedContext, CoreError> {
        prune::prepare_context(&self.config, input)
    }
}

impl Context for ContextBudgetPlugin {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let result = self.prepare_sync(input);
        Box::pin(std::future::ready(result))
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod manifest_tests;
