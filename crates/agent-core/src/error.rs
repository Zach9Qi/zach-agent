//! 统一错误类型 `CoreError`。

use std::fmt;

/// 上游模型拒收图片输入归一化后的统一 `CoreError::Provider.code`（T-133 / ADR-0030）。
pub const IMAGE_INPUT_REJECTED_CODE: &str = "image_input_rejected";

/// 微内核与全部插件 SPI 共享的结构化错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    /// 模型协议适配器或上游网关错误（HTTP 非 2xx、SSE error、流截断、畸形工具 JSON 等）。
    Provider {
        code: Option<String>,
        message: String,
        retryable: bool,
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
    /// 判断错误是否为上游模型返回的上下文窗口超限错误（见 ADR-0025 第 2 节）。
    #[must_use]
    pub fn is_context_window_exceeded(&self) -> bool {
        matches!(
            self,
            Self::Provider { code: Some(code), .. }
                if {
                    let trimmed = code.trim();
                    trimmed.eq_ignore_ascii_case("context_length_exceeded")
                        || trimmed.eq_ignore_ascii_case("model_context_window_exceeded")
                }
        )
    }

    /// 判断错误是否为上游模型拒收图片输入（格式/尺寸/动图/张数/不支持视觉，见 T-133）。
    #[must_use]
    pub fn is_image_input_rejected(&self) -> bool {
        matches!(
            self,
            Self::Provider { code: Some(code), .. }
                if code.trim().eq_ignore_ascii_case(IMAGE_INPUT_REJECTED_CODE)
        )
    }

    /// 判断错误是否为非上下文超窗、非限流/鉴权的 HTTP 413 请求体过大错误（仅在请求含图片时作为降级触发条件）。
    #[must_use]
    pub fn is_payload_too_large(&self) -> bool {
        if self.is_context_window_exceeded() {
            return false;
        }
        let Self::Provider {
            code,
            message,
            status_code: Some(413),
            ..
        } = self
        else {
            return false;
        };
        let is_rate_or_auth = code.as_deref().is_some_and(|raw| {
            let trimmed = raw.trim();
            trimmed.eq_ignore_ascii_case("rate_limit_exceeded")
                || trimmed.eq_ignore_ascii_case("rate_limit_error")
                || trimmed.eq_ignore_ascii_case("too_many_requests")
                || trimmed.eq_ignore_ascii_case("insufficient_quota")
                || trimmed.eq_ignore_ascii_case("quota_exceeded")
                || trimmed.eq_ignore_ascii_case("billing_hard_limit_reached")
                || trimmed.eq_ignore_ascii_case("authentication_error")
                || trimmed.eq_ignore_ascii_case("invalid_api_key")
                || trimmed.eq_ignore_ascii_case("permission_denied")
        });
        if is_rate_or_auth {
            return false;
        }
        let msg = message.to_ascii_lowercase();
        const RATE_MARKERS: &[&str] = &[
            "tokens per min",
            "requests per min",
            "tokens per sec",
            "tokens per day",
            "(tpm)",
            "(rpm)",
            "(tpd)",
            "rate limit",
            "rate_limit",
            "quota",
            "每分钟",
            "速率限制",
            "限流",
            "配额",
        ];
        !RATE_MARKERS.iter().any(|m| msg.contains(m))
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
