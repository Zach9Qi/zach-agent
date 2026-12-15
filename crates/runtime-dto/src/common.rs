//! 通用应用信息、平台枚举、结构化 IPC 错误与统一脱敏入口。

use agent_core::{CoreError, ProviderRecoveryAction};
use serde::{Deserialize, Serialize};

/// 前端展示的版本数据。字段名是 IPC 契约，改动需同步前端 `app-info` 类型定义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "app-info/")
)]
pub struct AppInfo {
    pub core_name: String,
    pub core_version: String,
    pub shell_version: String,
}

/// 宿主机平台标识，前端据此切换 macOS 原生交通灯留白与 Windows/Linux 自绘三键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "common/")
)]
pub enum PlatformDto {
    Macos,
    Windows,
    Linux,
}

impl PlatformDto {
    /// 返回当前编译目标对应的宿主机平台。
    #[must_use]
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::Macos
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
    }
}

/// 面向前端的稳定错误码枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "common/")
)]
pub enum IpcErrorCode {
    InvalidInput,
    InvalidWorkspace,
    Conflict,
    MissingApiKey,
    CredentialError,
    RunAlreadyActive,
    ProviderError,
    StorageError,
    InternalError,
}

/// 面向前端的结构化错误分类（ADR-0034 第 1 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "common/")
)]
pub enum ErrorCategoryDto {
    Transient,
    RateLimited,
    Auth,
    Billing,
    ContextOverflow,
    Fatal,
}

/// 经脱敏的结构化 IPC 错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "common/")
)]
pub struct IpcError {
    pub code: IpcErrorCode,
    pub message: String,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub category: Option<ErrorCategoryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub retry_after_ms: Option<u64>,
}

impl IpcError {
    #[must_use]
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::InvalidInput,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
            category: None,
            retry_after_ms: None,
        }
    }

    #[must_use]
    pub fn invalid_workspace(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::InvalidWorkspace,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
            category: None,
            retry_after_ms: None,
        }
    }

    #[must_use]
    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::Conflict,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
            category: None,
            retry_after_ms: None,
        }
    }

    #[must_use]
    pub fn missing_api_key(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::MissingApiKey,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
            category: Some(ErrorCategoryDto::Auth),
            retry_after_ms: None,
        }
    }

    #[must_use]
    pub fn run_already_active(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::RunAlreadyActive,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
            category: None,
            retry_after_ms: None,
        }
    }

    #[must_use]
    pub fn storage_error(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::StorageError,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
            category: None,
            retry_after_ms: None,
        }
    }

    #[must_use]
    pub fn internal_error(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::InternalError,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
            category: None,
            retry_after_ms: None,
        }
    }
}

/// 过滤空白字符串模型名，非空白时返回所有权副本。
#[must_use]
pub fn non_blank_model(model: Option<&str>) -> Option<String> {
    model
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

/// 复用全仓唯一脱敏入口 `security_redact::redact_text`，保持既有公开符号名称不变。
pub use security_redact::redact_text as redact_sensitive_text;

fn is_billing_error_code(code: Option<&str>) -> bool {
    code.is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed.eq_ignore_ascii_case("insufficient_quota")
            || trimmed.eq_ignore_ascii_case("quota_exceeded")
            || trimmed.eq_ignore_ascii_case("billing_hard_limit_reached")
    })
}

fn is_auth_error_code(code: Option<&str>) -> bool {
    code.is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed.eq_ignore_ascii_case("authentication_error")
            || trimmed.eq_ignore_ascii_case("invalid_api_key")
            || trimmed.eq_ignore_ascii_case("permission_denied")
    })
}

fn classify_provider_error_category(
    recovery: ProviderRecoveryAction,
    status_code: Option<u16>,
    code: Option<&str>,
) -> ErrorCategoryDto {
    if is_billing_error_code(code) {
        return ErrorCategoryDto::Billing;
    }
    if matches!(status_code, Some(401 | 403)) || is_auth_error_code(code) {
        return ErrorCategoryDto::Auth;
    }
    match recovery {
        ProviderRecoveryAction::TransientTransport => ErrorCategoryDto::Transient,
        ProviderRecoveryAction::RateLimitedOrOverloaded => ErrorCategoryDto::RateLimited,
        ProviderRecoveryAction::ContextOverflow => ErrorCategoryDto::ContextOverflow,
        ProviderRecoveryAction::Fatal => ErrorCategoryDto::Fatal,
    }
}

/// 将 `CoreError` 映射为结构化 `IpcError`，并在传输边界执行统一凭据脱敏。
#[must_use]
pub fn to_ipc_error(err: &CoreError) -> IpcError {
    match err {
        CoreError::InvalidInput { message } => IpcError {
            code: IpcErrorCode::InvalidInput,
            message: redact_sensitive_text(message),
            retryable: false,
            category: None,
            retry_after_ms: None,
        },
        CoreError::Credential { message } => IpcError {
            code: IpcErrorCode::CredentialError,
            message: redact_sensitive_text(message),
            retryable: false,
            category: Some(ErrorCategoryDto::Auth),
            retry_after_ms: None,
        },
        CoreError::Provider {
            code,
            recovery,
            retry_after_ms,
            status_code,
            ..
        } => {
            let category =
                classify_provider_error_category(*recovery, *status_code, code.as_deref());
            let retryable = matches!(
                category,
                ErrorCategoryDto::Transient | ErrorCategoryDto::RateLimited
            );
            IpcError {
                code: IpcErrorCode::ProviderError,
                message: redact_sensitive_text(&err.to_string()),
                retryable,
                category: Some(category),
                retry_after_ms: if retryable { *retry_after_ms } else { None },
            }
        }
        CoreError::Storage { message } => IpcError {
            code: IpcErrorCode::StorageError,
            message: redact_sensitive_text(message),
            retryable: false,
            category: None,
            retry_after_ms: None,
        },
        CoreError::Tool { .. }
        | CoreError::Context { .. }
        | CoreError::PolicyDenied { .. }
        | CoreError::Cancelled
        | CoreError::Internal { .. } => IpcError {
            code: IpcErrorCode::InternalError,
            message: redact_sensitive_text(&err.to_string()),
            retryable: false,
            category: None,
            retry_after_ms: None,
        },
    }
}
