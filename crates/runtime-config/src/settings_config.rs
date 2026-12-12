//! 通用运行偏好配置管理与原子落盘（`settings.json`，契约见 ADR-0021 第 1 节、ADR-0022 第 7 节、ADR-0025 第 1 节与 ADR-0030 第 4 节）。
//!
//! 约束：
//! - 缺失、损坏、含未知字段或非对象 JSON 时回退默认
//!   `{ maxSteps: null, reasoningEffort: null, terminalShell: null, autoCompactEnabled: true, autoCompactThresholdPercent: 85, attachmentRetentionDays: 30 }`；
//! - 加载路径中越界的 `maxSteps`、非跨协议通用档位的 `reasoningEffort` 与未知 `terminalShell` 字符串重置为 `None`，
//!   越界的 `autoCompactThresholdPercent` 静默回落 `85`，越界或非整数的 `attachmentRetentionDays` 静默回落 `30`，
//!   均不报错也不波及同文件其余有效字段。

use std::fs;
use std::path::Path;

use agent_core::{
    DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT, MAX_AUTO_COMPACT_THRESHOLD_PERCENT,
    MIN_AUTO_COMPACT_THRESHOLD_PERCENT, ReasoningEffort, UNIVERSAL_REASONING_EFFORTS,
};
use serde::{Deserialize, Serialize};

use runtime_dto::{IpcError, ReasoningEffortDto, TerminalShellPreferenceDto};

use crate::config_store::{SETTINGS_CONFIG_FILENAME, write_json_atomic};

/// 单轮最大执行步数允许最小值（ADR-0014 决策 7）。
pub const MIN_MAX_STEPS: u32 = 1;

/// 单轮最大执行步数允许最大值（ADR-0014 决策 7）。
pub const MAX_MAX_STEPS: u32 = 1_000;

/// 附件保留天数默认值（天，ADR-0030 第 4 节）。
pub const DEFAULT_ATTACHMENT_RETENTION_DAYS: u32 = 30;

/// 附件保留天数允许最大值（天，`0` 表示永久保留，ADR-0030 第 4 节）。
pub const MAX_ATTACHMENT_RETENTION_DAYS: u32 = 365;

const fn default_auto_compact_enabled() -> bool {
    true
}

const fn default_auto_compact_threshold_percent() -> u8 {
    DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT
}

const fn default_loaded_auto_compact_threshold_percent() -> u64 {
    DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT as u64
}

const fn default_attachment_retention_days() -> u32 {
    DEFAULT_ATTACHMENT_RETENTION_DAYS
}

/// 落盘至 `settings.json` 的通用运行偏好配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppSettingsConfig {
    #[serde(default)]
    pub max_steps: Option<u32>,
    #[serde(default)]
    pub reasoning_effort: Option<ReasoningEffortDto>,
    #[serde(default)]
    pub terminal_shell: Option<TerminalShellPreferenceDto>,
    #[serde(default = "default_auto_compact_enabled")]
    pub auto_compact_enabled: bool,
    #[serde(default = "default_auto_compact_threshold_percent")]
    pub auto_compact_threshold_percent: u8,
    #[serde(default = "default_attachment_retention_days")]
    pub attachment_retention_days: u32,
}

impl Default for AppSettingsConfig {
    fn default() -> Self {
        Self {
            max_steps: None,
            reasoning_effort: None,
            terminal_shell: None,
            auto_compact_enabled: default_auto_compact_enabled(),
            auto_compact_threshold_percent: default_auto_compact_threshold_percent(),
            attachment_retention_days: default_attachment_retention_days(),
        }
    }
}

/// 校验全局单轮最大执行步数：`None` 表示不设上限，非空时必须在 `1..=1000` 内（ADR-0014 决策 7）。
pub fn validate_max_steps(raw: Option<u32>) -> Result<Option<u32>, IpcError> {
    match raw {
        None => Ok(None),
        Some(v) if (MIN_MAX_STEPS..=MAX_MAX_STEPS).contains(&v) => Ok(Some(v)),
        Some(v) => Err(IpcError::invalid_input(format!(
            "单轮最大步数须在 {MIN_MAX_STEPS} 到 {MAX_MAX_STEPS} 之间，当前为 {v}"
        ))),
    }
}

/// 校验全局思考推理强度：`None` 表示关闭思考开关，非空时须属于跨协议通用档位（`UNIVERSAL_REASONING_EFFORTS`）。
pub fn validate_universal_reasoning_effort(
    raw: Option<ReasoningEffortDto>,
) -> Result<Option<ReasoningEffortDto>, IpcError> {
    match raw {
        None => Ok(None),
        Some(effort) if UNIVERSAL_REASONING_EFFORTS.contains(&ReasoningEffort::from(effort)) => {
            Ok(Some(effort))
        }
        Some(effort) => Err(IpcError::invalid_input(format!(
            "全局思考强度仅支持跨协议通用档位（low/medium/high/xhigh/max），不支持 `{effort:?}`"
        ))),
    }
}

/// 校验自动压缩触发阈值百分比：遵循“仅可提前”原则，写盘期必须在 `50..=85` 内（ADR-0025 第 1 节）。
pub fn validate_auto_compact_threshold_percent(raw: u8) -> Result<u8, IpcError> {
    if (MIN_AUTO_COMPACT_THRESHOLD_PERCENT..=MAX_AUTO_COMPACT_THRESHOLD_PERCENT).contains(&raw) {
        Ok(raw)
    } else {
        Err(IpcError::invalid_input(format!(
            "自动压缩触发阈值百分比须在 {MIN_AUTO_COMPACT_THRESHOLD_PERCENT} 到 {MAX_AUTO_COMPACT_THRESHOLD_PERCENT} 之间（仅可提前触发），当前为 {raw}"
        )))
    }
}

/// 校验附件保留天数：`0` 表示永久保留，写盘期必须在 `0..=365` 内（ADR-0030 第 4 节）。
pub fn validate_attachment_retention_days(raw: u32) -> Result<u32, IpcError> {
    if raw <= MAX_ATTACHMENT_RETENTION_DAYS {
        Ok(raw)
    } else {
        Err(IpcError::invalid_input(format!(
            "附件保留天数须在 0 到 {MAX_ATTACHMENT_RETENTION_DAYS} 之间（0 表示永久保留），当前为 {raw}"
        )))
    }
}

/// 校验完整 `AppSettingsConfig` 并返回归一化副本。
pub fn validate_app_settings_config(
    config: &AppSettingsConfig,
) -> Result<AppSettingsConfig, IpcError> {
    let max_steps = validate_max_steps(config.max_steps)?;
    let reasoning_effort = validate_universal_reasoning_effort(config.reasoning_effort)?;
    let auto_compact_threshold_percent =
        validate_auto_compact_threshold_percent(config.auto_compact_threshold_percent)?;
    let attachment_retention_days =
        validate_attachment_retention_days(config.attachment_retention_days)?;
    Ok(AppSettingsConfig {
        max_steps,
        reasoning_effort,
        terminal_shell: config.terminal_shell,
        auto_compact_enabled: config.auto_compact_enabled,
        auto_compact_threshold_percent,
        attachment_retention_days,
    })
}

/// 在磁盘加载路径清理越界或非通用档位的字段，防止仅因取值不合法触发整文件回退。
fn sanitize_loaded_settings_bounds(settings: &mut AppSettingsConfig) {
    if let Some(steps) = settings.max_steps
        && !(MIN_MAX_STEPS..=MAX_MAX_STEPS).contains(&steps)
    {
        settings.max_steps = None;
    }
    if let Some(effort) = settings.reasoning_effort
        && !UNIVERSAL_REASONING_EFFORTS.contains(&ReasoningEffort::from(effort))
    {
        settings.reasoning_effort = None;
    }
    if !(MIN_AUTO_COMPACT_THRESHOLD_PERCENT..=MAX_AUTO_COMPACT_THRESHOLD_PERCENT)
        .contains(&settings.auto_compact_threshold_percent)
    {
        settings.auto_compact_threshold_percent = DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT;
    }
    if settings.attachment_retention_days > MAX_ATTACHMENT_RETENTION_DAYS {
        settings.attachment_retention_days = DEFAULT_ATTACHMENT_RETENTION_DAYS;
    }
}

fn parse_loaded_attachment_retention_days(raw: Option<serde_json::Value>) -> u32 {
    raw.and_then(|val| val.as_u64())
        .and_then(|num| u32::try_from(num).ok())
        .filter(|&days| days <= MAX_ATTACHMENT_RETENTION_DAYS)
        .unwrap_or(DEFAULT_ATTACHMENT_RETENTION_DAYS)
}

/// 仅用于磁盘加载期的宽容反序列化视图：`terminalShell` 按原始字符串读入，未知值归 `None` 且不波及同文件其余字段；
/// `attachmentRetentionDays` 按通用 JSON 值读入，越界、负数或非整数仅单字段回落 `30`。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LoadedAppSettingsConfig {
    #[serde(default)]
    max_steps: Option<u32>,
    #[serde(default)]
    reasoning_effort: Option<ReasoningEffortDto>,
    #[serde(default)]
    terminal_shell: Option<String>,
    #[serde(default = "default_auto_compact_enabled")]
    auto_compact_enabled: bool,
    #[serde(default = "default_loaded_auto_compact_threshold_percent")]
    auto_compact_threshold_percent: u64,
    #[serde(default)]
    attachment_retention_days: Option<serde_json::Value>,
}

/// 从磁盘加载 `settings.json`；文件不存在、损坏、含未知字段或非对象时回退默认配置。
///
/// 越界的 `maxSteps`、非通用 `reasoningEffort`、未知 `terminalShell` 字符串、越界的 `autoCompactThresholdPercent`
/// 与越界/非整数的 `attachmentRetentionDays` 在加载期分别回退默认值且不报错。
#[must_use]
pub fn load_settings_config_or_default(path: &Path) -> AppSettingsConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return AppSettingsConfig::default();
    };
    let Ok(raw) = serde_json::from_str::<LoadedAppSettingsConfig>(&text) else {
        return AppSettingsConfig::default();
    };
    let mut parsed = AppSettingsConfig {
        max_steps: raw.max_steps,
        reasoning_effort: raw.reasoning_effort,
        terminal_shell: raw
            .terminal_shell
            .as_deref()
            .and_then(TerminalShellPreferenceDto::from_wire_str),
        auto_compact_enabled: raw.auto_compact_enabled,
        auto_compact_threshold_percent: u8::try_from(raw.auto_compact_threshold_percent)
            .unwrap_or(DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT),
        attachment_retention_days: parse_loaded_attachment_retention_days(
            raw.attachment_retention_days,
        ),
    };
    sanitize_loaded_settings_bounds(&mut parsed);
    validate_app_settings_config(&parsed).unwrap_or_default()
}

/// 在目标文件同一父目录下写临时文件、刷盘后 `rename` 原子替换 `settings.json`。
pub fn save_settings_config_atomic(
    path: &Path,
    config: &AppSettingsConfig,
) -> Result<(), IpcError> {
    let validated = validate_app_settings_config(config)?;
    let payload = serde_json::to_vec_pretty(&validated)
        .map_err(|err| IpcError::internal_error(format!("序列化运行偏好配置失败：{err}")))?;
    write_json_atomic(path, SETTINGS_CONFIG_FILENAME, &payload)
}

#[cfg(test)]
#[path = "tests/settings_config.rs"]
mod tests;
