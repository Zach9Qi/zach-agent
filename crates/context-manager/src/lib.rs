#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! zach-agent 四层渐进式上下文管理插件（实现 `agent_core::Context` SPI）。
//!
//! 职责边界（见 ADR-0025）：
//! - 第 0 层：混合水位观测（`Exact` / `ExactPlusDelta` / `Estimated` + 六模块等比归一化 `ContextTokenBreakdown`）与检查点切片恢复；
//! - 第 1 层：低水位零前缀扰动与超大 `ToolResult` 头尾软保护；
//! - 第 2 层：复用会话激活模型的安全切点检查点式滚动增量结构化摘要（禁工具、禁推理、可取消）；
//! - 第 3 层：协议不变量清理、旧轮/旧原子组丢弃与 UTF-8 水平衡确定性兜底。

mod config;
mod estimate;
mod pipeline;
mod prune;

use std::fmt;
use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CompactionRecord, CompactionRequest, Context, ContextInput,
    ContextTelemetry, CoreError, ModelProvider, PostModelContextInput, PreparedContext,
    RetrySleeper,
};

pub use config::{
    ContextBudgetConfig, ContextManagerConfig, DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT,
    DEFAULT_COMPACT_BUFFER_TOKENS, DEFAULT_CONTEXT_WINDOW_TOKENS, DEFAULT_KEEP_RECENT_TOKENS,
    DEFAULT_MAX_RESERVE_PERCENT, DEFAULT_MICRO_PRUNE_KEEP_HEAD_BYTES,
    DEFAULT_MICRO_PRUNE_KEEP_TAIL_BYTES, DEFAULT_MICRO_PRUNE_SOFT_CAP_BYTES,
    DEFAULT_MICRO_PRUNE_SOFT_CAP_TOKENS, DEFAULT_OUTPUT_RESERVE_TOKENS,
    DEFAULT_SAFETY_MARGIN_TOKENS, MAX_ALLOWED_RESERVE_PERCENT, MAX_AUTO_COMPACT_THRESHOLD_PERCENT,
    MIN_AUTO_COMPACT_THRESHOLD_PERCENT, SUMMARY_OUTPUT_MAX_TOKENS,
};
pub use estimate::{
    BLOCK_OVERHEAD_TOKENS, IMAGE_TOKEN_ESTIMATE, ImageTokenContext, MESSAGE_OVERHEAD_TOKENS,
    OPAQUE_OVERHEAD_TOKENS, REQUEST_OVERHEAD_TOKENS, SYSTEM_OVERHEAD_TOKENS,
    THINKING_OVERHEAD_TOKENS, TOOL_DEF_OVERHEAD_TOKENS, TOOL_RESULT_OVERHEAD_TOKENS,
    TOOL_USE_OVERHEAD_TOKENS, estimate_image_tokens, estimate_message_tokens,
    estimate_message_tokens_for, estimate_request_tokens, estimate_request_tokens_for,
    estimate_text_tokens,
};
pub use pipeline::{
    ACTIVE_SKILL_REINJECT_SINGLE_MAX_TOKENS, ACTIVE_SKILL_REINJECT_TOTAL_MAX_TOKENS,
    MICRO_PRUNE_NOTICE_MARKER,
};
pub use prune::{COMPACT_TRUNCATION_NOTICE, TRUNCATION_NOTICE};

/// 实现 `agent_core::Context` SPI 的四层渐进式上下文管理插件。
#[derive(Clone, Default)]
pub struct ContextManagerPlugin {
    config: ContextManagerConfig,
    retry_sleeper: Option<Arc<dyn RetrySleeper>>,
}

impl fmt::Debug for ContextManagerPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContextManagerPlugin")
            .field("config", &self.config)
            .field("has_retry_sleeper", &self.retry_sleeper.is_some())
            .finish()
    }
}

impl ContextManagerPlugin {
    /// 使用指定上下文管理配置构造插件实例（默认空休眠，保持零异步运行时依赖）。
    #[must_use]
    pub const fn new(config: ContextManagerConfig) -> Self {
        Self {
            config,
            retry_sleeper: None,
        }
    }

    /// 仅自定义底层预算配置、其余四层参数沿用默认值构造插件实例。
    #[must_use]
    pub fn with_budget(budget: ContextBudgetConfig) -> Self {
        Self {
            config: ContextManagerConfig {
                budget,
                ..ContextManagerConfig::default()
            },
            retry_sleeper: None,
        }
    }

    /// 注入摘要路径轻量重试使用的异步休眠实现（生产环境由 `RuntimeOrchestrator` 注入 `TokioRetrySleeper`）。
    #[must_use]
    pub fn with_retry_sleeper(mut self, sleeper: Arc<dyn RetrySleeper>) -> Self {
        self.retry_sleeper = Some(sleeper);
        self
    }

    /// 返回当前生效的上下文管理配置引用。
    #[must_use]
    pub const fn config(&self) -> &ContextManagerConfig {
        &self.config
    }

    /// 同步执行第 0、1、3 层上下文准备与确定性裁剪（供无异步场景与单测复用）。
    pub fn prepare_sync(&self, input: ContextInput) -> Result<PreparedContext, CoreError> {
        pipeline::prepare_context(&self.config, input)
    }

    /// 同步推导单步模型返回权威用量后的步末精确上下文遥测（T-128）。
    #[must_use]
    pub fn observe_step_usage_sync(
        &self,
        input: PostModelContextInput,
    ) -> Option<ContextTelemetry> {
        pipeline::observe_post_model_context(&self.config, input)
    }
}

impl Context for ContextManagerPlugin {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        let result = self.prepare_sync(input);
        Box::pin(std::future::ready(result))
    }

    fn compact<'a>(
        &'a self,
        req: CompactionRequest,
        provider: &'a dyn ModelProvider,
        cancel: CancelToken,
    ) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>> {
        Box::pin(pipeline::compact_context(
            &self.config,
            req,
            provider,
            cancel,
            self.retry_sleeper.as_deref(),
        ))
    }

    fn observe_step_usage(&self, input: PostModelContextInput) -> Option<ContextTelemetry> {
        self.observe_step_usage_sync(input)
    }
}

#[cfg(test)]
#[path = "tests/active_skills.rs"]
mod active_skills_tests;
#[cfg(test)]
#[path = "tests/pipeline.rs"]
mod pipeline_tests;
