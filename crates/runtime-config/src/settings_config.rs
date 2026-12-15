//! 通用运行偏好配置管理与原子落盘（`settings.json`，契约见 ADR-0021 第 1 节、ADR-0022 第 7 节、ADR-0025 第 1 节与 ADR-0032 第 3 节）。
//!
//! 约束：
//! - 缺失、损坏、含未知字段（含旧键 `reasoningEffort`）或非对象 JSON 时回退默认
//!   `{ maxSteps: null, defaultReasoningEffort: "high", terminalShell: null, autoCompactEnabled: true, autoCompactThresholdPercent: 85, defaultPresetId: null, externalInstructionsEnabled: true }`；
//! - 加载路径中越界的 `maxSteps`、未知 `terminalShell` 与非法空白/非 slug 的 `defaultPresetId` 重置为 `None`，
//!   非跨协议通用档位的 `defaultReasoningEffort` 清洗回默认 `high`（显式 `null` 保留关闭），
//!   越界的 `autoCompactThresholdPercent` 静默回落 `85`，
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

/// 新配置持久化默认思考推理强度（T-147：默认开启且为 `high`）。
pub const DEFAULT_REASONING_EFFORT: Option<ReasoningEffortDto> = Some(ReasoningEffortDto::High);

const fn default_reasoning_effort() -> Option<ReasoningEffortDto> {
    DEFAULT_REASONING_EFFORT
}

const fn default_auto_compact_enabled() -> bool {
    true
}

const fn default_auto_compact_threshold_percent() -> u8 {
    DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT
}

const fn default_loaded_auto_compact_threshold_percent() -> u64 {
    DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT as u64
}

const fn default_external_instructions_enabled() -> bool {
    true
}

/// 预设 ID（slug）最大字节数（ADR-0032 第 5 节：`^[a-z0-9][a-z0-9_-]{0,63}$`）。
pub const MAX_PRESET_SLUG_BYTES: usize = 64;

/// 校验字符串是否为合法本地资产 slug（`^[a-z0-9][a-z0-9_-]{0,63}$` 且非 Windows 保留设备名）。
#[must_use]
pub fn is_valid_preset_slug(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_PRESET_SLUG_BYTES {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(*b, b'_' | b'-'))
    {
        return false;
    }
    !matches!(
        raw,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

/// 落盘至 `settings.json` 的通用运行偏好配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppSettingsConfig {
    #[serde(default)]
    pub max_steps: Option<u32>,
    #[serde(default = "default_reasoning_effort")]
    pub default_reasoning_effort: Option<ReasoningEffortDto>,
    #[serde(default)]
    pub terminal_shell: Option<TerminalShellPreferenceDto>,
    #[serde(default = "default_auto_compact_enabled")]
    pub auto_compact_enabled: bool,
    #[serde(default = "default_auto_compact_threshold_percent")]
    pub auto_compact_threshold_percent: u8,
    #[serde(default)]
    pub default_preset_id: Option<String>,
    #[serde(default = "default_external_instructions_enabled")]
    pub external_instructions_enabled: bool,
    /// 是否启用延长缓存保留（Anthropic 1h TTL / OpenAI 新代付费 12h；默认 `false`，ADR-0033 第 2、4 节）。
    #[serde(default)]
    pub extended_prompt_cache_ttl: bool,
}

impl Default for AppSettingsConfig {
    fn default() -> Self {
        Self {
            max_steps: None,
            default_reasoning_effort: default_reasoning_effort(),
            terminal_shell: None,
            auto_compact_enabled: default_auto_compact_enabled(),
            auto_compact_threshold_percent: default_auto_compact_threshold_percent(),
            default_preset_id: None,
            external_instructions_enabled: default_external_instructions_enabled(),
            extended_prompt_cache_ttl: false,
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

/// 校验思考推理强度：`None` 表示关闭思考开关，非空时须属于跨协议通用档位（`UNIVERSAL_REASONING_EFFORTS`）。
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

/// 校验全局默认角色预设 ID：`None` 表示通用态，非空时须为合法 slug（ADR-0032 第 3、5 节）。
pub fn validate_default_preset_id(raw: Option<&str>) -> Result<Option<String>, IpcError> {
    match raw {
        None => Ok(None),
        Some(slug) if is_valid_preset_slug(slug) => Ok(Some(slug.to_owned())),
        Some(slug) => Err(IpcError::invalid_input(format!(
            "默认预设 ID 须符合 slug 规范（小写字母/数字开头，1~{MAX_PRESET_SLUG_BYTES} 位 `[a-z0-9_-]` 且非保留名），当前为 `{slug}`"
        ))),
    }
}

/// 校验完整 `AppSettingsConfig` 并返回归一化副本。
pub fn validate_app_settings_config(
    config: &AppSettingsConfig,
) -> Result<AppSettingsConfig, IpcError> {
    let max_steps = validate_max_steps(config.max_steps)?;
    let default_reasoning_effort =
        validate_universal_reasoning_effort(config.default_reasoning_effort)?;
    let auto_compact_threshold_percent =
        validate_auto_compact_threshold_percent(config.auto_compact_threshold_percent)?;
    let default_preset_id = validate_default_preset_id(config.default_preset_id.as_deref())?;
    Ok(AppSettingsConfig {
        max_steps,
        default_reasoning_effort,
        terminal_shell: config.terminal_shell,
        auto_compact_enabled: config.auto_compact_enabled,
        auto_compact_threshold_percent,
        default_preset_id,
        external_instructions_enabled: config.external_instructions_enabled,
        extended_prompt_cache_ttl: config.extended_prompt_cache_ttl,
    })
}

/// 在磁盘加载路径清理越界、非通用档位或非法 slug 的字段，防止仅因取值不合法触发整文件回退。
fn sanitize_loaded_settings_bounds(settings: &mut AppSettingsConfig) {
    if let Some(steps) = settings.max_steps
        && !(MIN_MAX_STEPS..=MAX_MAX_STEPS).contains(&steps)
    {
        settings.max_steps = None;
    }
    if let Some(effort) = settings.default_reasoning_effort
        && !UNIVERSAL_REASONING_EFFORTS.contains(&ReasoningEffort::from(effort))
    {
        settings.default_reasoning_effort = DEFAULT_REASONING_EFFORT;
    }
    if !(MIN_AUTO_COMPACT_THRESHOLD_PERCENT..=MAX_AUTO_COMPACT_THRESHOLD_PERCENT)
        .contains(&settings.auto_compact_threshold_percent)
    {
        settings.auto_compact_threshold_percent = DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT;
    }
    if let Some(ref slug) = settings.default_preset_id
        && !is_valid_preset_slug(slug)
    {
        settings.default_preset_id = None;
    }
}

/// 仅用于磁盘加载期的宽容反序列化视图：`terminalShell` 按原始字符串读入，未知值归 `None` 且不波及同文件其余字段。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LoadedAppSettingsConfig {
    #[serde(default)]
    max_steps: Option<u32>,
    #[serde(default = "default_reasoning_effort")]
    default_reasoning_effort: Option<ReasoningEffortDto>,
    #[serde(default)]
    terminal_shell: Option<String>,
    #[serde(default = "default_auto_compact_enabled")]
    auto_compact_enabled: bool,
    #[serde(default = "default_loaded_auto_compact_threshold_percent")]
    auto_compact_threshold_percent: u64,
    #[serde(default)]
    default_preset_id: Option<String>,
    #[serde(default = "default_external_instructions_enabled")]
    external_instructions_enabled: bool,
    #[serde(default)]
    extended_prompt_cache_ttl: bool,
}

/// 从磁盘加载 `settings.json`；文件不存在、损坏、含未知字段（含旧键 `reasoningEffort`）或非对象时回退默认配置。
///
/// 越界的 `maxSteps`、非通用 `defaultReasoningEffort`（清洗回 `high`，显式 `null` 保留关闭）、
/// 未知 `terminalShell` 字符串、越界的 `autoCompactThresholdPercent` 与非法空白/非 slug 的 `defaultPresetId`
/// 在加载期分别回退默认值且不报错。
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
        default_reasoning_effort: raw.default_reasoning_effort,
        terminal_shell: raw
            .terminal_shell
            .as_deref()
            .and_then(TerminalShellPreferenceDto::from_wire_str),
        auto_compact_enabled: raw.auto_compact_enabled,
        auto_compact_threshold_percent: u8::try_from(raw.auto_compact_threshold_percent)
            .unwrap_or(DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT),
        default_preset_id: raw.default_preset_id,
        external_instructions_enabled: raw.external_instructions_enabled,
        extended_prompt_cache_ttl: raw.extended_prompt_cache_ttl,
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
