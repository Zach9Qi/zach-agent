//! 统一错误类型 `CoreError` 与模型提供方四态恢复动作 `ProviderRecoveryAction`。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 上游模型提供方错误的四态恢复分类（ADR-0034 第 1 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderRecoveryAction {
    /// 建连/响应头超时、TLS/I/O 错误、SSE 中途断流、SSE 空闲超时、HTTP 500/502/503/504。
    TransientTransport,
    /// 真 HTTP 429 限流或 529 过载（不含欠费/配额耗尽伪 429）。
    RateLimitedOrOverloaded,
    /// 上下文窗口超限（走超窗压缩恢复而非网络退避重试）。
    ContextOverflow,
    /// HTTP 400/401/403/404/422/501、鉴权失败、配置错误、JSON 畸形、欠费伪 429，0 次重试。
    Fatal,
}

impl ProviderRecoveryAction {
    /// 是否属于网络层单步自动重试覆盖的可恢复分类。
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::TransientTransport | Self::RateLimitedOrOverloaded
        )
    }
}

/// 微内核与全部插件 SPI 共享的结构化错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    /// 模型协议适配器或上游网关错误（HTTP 非 2xx、SSE error、流截断、畸形工具 JSON 等）。
    Provider {
        code: Option<String>,
        message: String,
        recovery: ProviderRecoveryAction,
        retry_after_ms: Option<u64>,
        status_code: Option<u16>,
    },
    /// 工具执行期宿主级失败；可恢复的工具业务报错优先以 `ToolOutput { is_error: true }` 回喂模型。
    Tool { tool_name: String, message: String },
    /// 会话或 Trace 存储读写失败。
    Storage { message: String },
    /// 上下文组装或裁剪失败。
    Context { message: String },
    /// 系统钥匙串或凭据后端故障（未配置密钥本身返回 `Ok(None)`，不算错误）。
    Credential { message: String },
    /// 调用方入参不满足前置条件。
    InvalidInput { message: String },
    /// 安全策略或 Hook 明确拒绝执行。
    PolicyDenied { reason: String },
    /// 操作被 `CancelToken` 取消。
    Cancelled,
    /// 不应发生的内部不变量破坏。
    Internal { message: String },
}

impl CoreError {
    /// 判断错误是否为上游模型返回的上下文窗口超限错误（见 ADR-0025 第 2 节、ADR-0034 第 1 节）。
    #[must_use]
    pub fn is_context_window_exceeded(&self) -> bool {
        match self {
            Self::Provider {
                recovery: ProviderRecoveryAction::ContextOverflow,
                ..
            } => true,
            Self::Provider {
                code: Some(code),
                status_code,
                ..
            } => {
                status_code.is_none_or(|s| matches!(s, 400 | 413 | 422 | 500)) && {
                    let trimmed = code.trim();
                    trimmed.eq_ignore_ascii_case("context_length_exceeded")
                        || trimmed.eq_ignore_ascii_case("model_context_window_exceeded")
                }
            }
            _ => false,
        }
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider {
                code,
                message,
                status_code,
                ..
            } => {
                write!(f, "模型提供方错误")?;
                if let Some(status) = status_code {
                    write!(f, " (HTTP {status})")?;
                }
                if let Some(code) = code {
                    write!(f, " [{code}]")?;
                }
                write!(f, ": {message}")
            }
            Self::Tool { tool_name, message } => {
                write!(f, "工具 `{tool_name}` 执行失败: {message}")
            }
            Self::Storage { message } => write!(f, "存储操作失败: {message}"),
            Self::Context { message } => write!(f, "上下文准备失败: {message}"),
            Self::Credential { message } => write!(f, "凭据访问失败: {message}"),
            Self::InvalidInput { message } => write!(f, "输入参数无效: {message}"),
            Self::PolicyDenied { reason } => write!(f, "策略拒绝执行: {reason}"),
            Self::Cancelled => write!(f, "操作已取消"),
            Self::Internal { message } => write!(f, "内核内部错误: {message}"),
        }
    }
}

impl std::error::Error for CoreError {}
