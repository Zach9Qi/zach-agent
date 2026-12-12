//! 通用运行偏好配置管理与原子落盘（`settings.json`，契约见 ADR-0021 第 1 节、ADR-0022 第 7 节与 ADR-0025 第 1 节）。
//!
//! 约束：
//! - 缺失、损坏、含未知字段或非对象 JSON 时回退默认
//!   `{ maxSteps: null, reasoningEffort: null, terminalShell: null, autoCompactEnabled: true, autoCompactThresholdPercent: 85 }`；
//! - 加载路径中越界的 `maxSteps`、非跨协议通用档位的 `reasoningEffort` 与未知 `terminalShell` 字符串重置为 `None`，
//!   越界的 `autoCompactThresholdPercent` 静默回落 `85`，均不报错也不波及同文件其余有效字段。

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

const fn default_auto_compact_enabled() -> bool {
    true
}

const fn default_auto_compact_threshold_percent() -> u8 {
    DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT
}

const fn default_loaded_auto_compact_threshold_percent() -> u64 {
    DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT as u64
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
}

impl Default for AppSettingsConfig {
    fn default() -> Self {
        Self {
            max_steps: None,
            reasoning_effort: None,
            terminal_shell: None,
            auto_compact_enabled: default_auto_compact_enabled(),
            auto_compact_threshold_percent: default_auto_compact_threshold_percent(),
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

/// 校验完整 `AppSettingsConfig` 并返回归一化副本。
pub fn validate_app_settings_config(
    config: &AppSettingsConfig,
) -> Result<AppSettingsConfig, IpcError> {
    let max_steps = validate_max_steps(config.max_steps)?;
    let reasoning_effort = validate_universal_reasoning_effort(config.reasoning_effort)?;
    let auto_compact_threshold_percent =
        validate_auto_compact_threshold_percent(config.auto_compact_threshold_percent)?;
    Ok(AppSettingsConfig {
        max_steps,
        reasoning_effort,
        terminal_shell: config.terminal_shell,
        auto_compact_enabled: config.auto_compact_enabled,
        auto_compact_threshold_percent,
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
}

/// 仅用于磁盘加载期的宽容反序列化视图：`terminalShell` 按原始字符串读入，未知值归 `None` 且不波及同文件其余字段。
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
}

/// 从磁盘加载 `settings.json`；文件不存在、损坏、含未知字段或非对象时回退默认配置。
///
/// 越界的 `maxSteps`、非通用 `reasoningEffort`、未知 `terminalShell` 字符串与越界的 `autoCompactThresholdPercent`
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
        reasoning_effort: raw.reasoning_effort,
        terminal_shell: raw
            .terminal_shell
            .as_deref()
            .and_then(TerminalShellPreferenceDto::from_wire_str),
        auto_compact_enabled: raw.auto_compact_enabled,
        auto_compact_threshold_percent: u8::try_from(raw.auto_compact_threshold_percent)
            .unwrap_or(DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT),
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
mod tests {
    use super::*;
    use runtime_dto::IpcErrorCode;
    use serde_json::{Value, json};

    fn test_path(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-settings-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        (dir.clone(), dir.join("settings.json"))
    }

    fn assert_load(path: &Path, raw: &str, expected: &AppSettingsConfig) {
        fs::write(path, raw).unwrap();
        assert_eq!(
            &load_settings_config_or_default(path),
            expected,
            "输入：{raw}"
        );
    }

    fn assert_invalid_save(path: &Path, cfg: &AppSettingsConfig) {
        let err = save_settings_config_atomic(path, cfg).unwrap_err();
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }

    #[test]
    fn defaults_and_missing_file_load_expected_values() {
        let (_dir, path) = test_path("default");
        let defaults = AppSettingsConfig::default();
        assert_eq!(
            defaults,
            AppSettingsConfig {
                max_steps: None,
                reasoning_effort: None,
                terminal_shell: None,
                auto_compact_enabled: true,
                auto_compact_threshold_percent: DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT,
            }
        );
        assert_eq!(load_settings_config_or_default(&path), defaults);
        assert!(!path.exists(), "读取缺失 settings.json 不得创建文件");
    }

    #[test]
    fn validates_bounds_and_rejects_invalid_save_without_disk_write() {
        let (_dir, path) = test_path("validate");

        assert_eq!(validate_max_steps(None).unwrap(), None);
        assert_eq!(validate_max_steps(Some(1)).unwrap(), Some(1));
        assert_eq!(validate_max_steps(Some(1000)).unwrap(), Some(1000));
        assert_eq!(validate_universal_reasoning_effort(None).unwrap(), None);
        for valid in [
            ReasoningEffortDto::Low,
            ReasoningEffortDto::Medium,
            ReasoningEffortDto::High,
            ReasoningEffortDto::XHigh,
            ReasoningEffortDto::Max,
        ] {
            assert_eq!(
                validate_universal_reasoning_effort(Some(valid)).unwrap(),
                Some(valid)
            );
        }
        for valid_pct in [50u8, 70, 85] {
            assert_eq!(
                validate_auto_compact_threshold_percent(valid_pct).unwrap(),
                valid_pct
            );
        }

        for bad in [0u32, 1001] {
            assert_eq!(
                validate_max_steps(Some(bad)).unwrap_err().code,
                IpcErrorCode::InvalidInput
            );
            assert_invalid_save(
                &path,
                &AppSettingsConfig {
                    max_steps: Some(bad),
                    ..Default::default()
                },
            );
        }
        for bad_effort in [ReasoningEffortDto::Off, ReasoningEffortDto::Minimal] {
            assert_invalid_save(
                &path,
                &AppSettingsConfig {
                    reasoning_effort: Some(bad_effort),
                    ..Default::default()
                },
            );
        }
        for bad_pct in [0u8, 49, 86, 100, 255] {
            assert_eq!(
                validate_auto_compact_threshold_percent(bad_pct)
                    .unwrap_err()
                    .code,
                IpcErrorCode::InvalidInput
            );
            assert_invalid_save(
                &path,
                &AppSettingsConfig {
                    auto_compact_threshold_percent: bad_pct,
                    ..Default::default()
                },
            );
        }
        assert!(!path.exists(), "校验失败不得创建 settings.json");
    }

    #[test]
    fn loads_valid_sanitizes_out_of_range_and_preserves_missing_field_defaults() {
        let (dir, path) = test_path("load");
        fs::create_dir_all(&dir).unwrap();

        let cases = [
            (
                r#"{"maxSteps": 25, "reasoningEffort": "high", "terminalShell": "gitBash", "autoCompactEnabled": false, "autoCompactThresholdPercent": 65}"#.to_owned(),
                AppSettingsConfig {
                    max_steps: Some(25),
                    reasoning_effort: Some(ReasoningEffortDto::High),
                    terminal_shell: Some(TerminalShellPreferenceDto::GitBash),
                    auto_compact_enabled: false,
                    auto_compact_threshold_percent: 65,
                },
            ),
            ("{}".to_owned(), AppSettingsConfig::default()),
            (r#"{"maxSteps": 12}"#.to_owned(), AppSettingsConfig { max_steps: Some(12), ..Default::default() }),
            (r#"{"maxSteps": 0}"#.to_owned(), AppSettingsConfig::default()),
            (r#"{"maxSteps": 5000}"#.to_owned(), AppSettingsConfig::default()),
            (r#"{"maxSteps": 12, "reasoningEffort": "none"}"#.to_owned(), AppSettingsConfig { max_steps: Some(12), ..Default::default() }),
            (r#"{"maxSteps": 12, "reasoningEffort": "minimal"}"#.to_owned(), AppSettingsConfig { max_steps: Some(12), ..Default::default() }),
        ];
        for (raw, expected) in &cases {
            assert_load(&path, raw, expected);
        }
        for bad_shell in ["cmd", "sh", "fish"] {
            let raw = format!(
                r#"{{"maxSteps": 40, "reasoningEffort": "high", "terminalShell": "{bad_shell}"}}"#
            );
            assert_load(
                &path,
                &raw,
                &AppSettingsConfig {
                    max_steps: Some(40),
                    reasoning_effort: Some(ReasoningEffortDto::High),
                    ..Default::default()
                },
            );
        }
        for bad_pct in [0u64, 49, 86, 255, 300] {
            let raw = format!(
                r#"{{"maxSteps": 40, "reasoningEffort": "high", "terminalShell": "pwsh", "autoCompactEnabled": false, "autoCompactThresholdPercent": {bad_pct}}}"#
            );
            assert_load(
                &path,
                &raw,
                &AppSettingsConfig {
                    max_steps: Some(40),
                    reasoning_effort: Some(ReasoningEffortDto::High),
                    terminal_shell: Some(TerminalShellPreferenceDto::Pwsh),
                    auto_compact_enabled: false,
                    auto_compact_threshold_percent: 85,
                },
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_on_corrupt_unknown_or_non_object_and_saves_atomically() {
        let (dir, _) = test_path("atomic");
        let path = dir.join("deep").join("settings.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        for bad_raw in [
            "{ not valid json",
            r#"{"maxSteps": 25, "extra": true}"#,
            r#"{"activeProfileId": "anthropic", "profiles": [], "maxSteps": 25}"#,
            "[]",
            "123",
            r#""hello""#,
            "null",
            r#"{"maxSteps": -1}"#,
            r#"{"maxSteps": "25"}"#,
            r#"{"reasoningEffort": "invalid_tier"}"#,
            r#"{"maxSteps": 40, "terminalShell": 123}"#,
            r#"{"autoCompactThresholdPercent": -1}"#,
            r#"{"autoCompactThresholdPercent": "85"}"#,
            r#"{"autoCompactThresholdPercent": null}"#,
            r#"{"autoCompactEnabled": "true"}"#,
        ] {
            assert_load(&path, bad_raw, &AppSettingsConfig::default());
        }

        let cfg = AppSettingsConfig {
            max_steps: Some(40),
            reasoning_effort: Some(ReasoningEffortDto::XHigh),
            terminal_shell: Some(TerminalShellPreferenceDto::Pwsh),
            auto_compact_enabled: false,
            auto_compact_threshold_percent: 70,
        };
        save_settings_config_atomic(&path, &cfg).unwrap();
        let disk_json: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            disk_json,
            json!({ "maxSteps": 40, "reasoningEffort": "xhigh", "terminalShell": "pwsh", "autoCompactEnabled": false, "autoCompactThresholdPercent": 70 })
        );
        assert_eq!(load_settings_config_or_default(&path), cfg);

        assert_invalid_save(
            &path,
            &AppSettingsConfig {
                auto_compact_threshold_percent: 49,
                ..cfg.clone()
            },
        );
        assert_eq!(load_settings_config_or_default(&path), cfg);

        save_settings_config_atomic(&path, &AppSettingsConfig::default()).unwrap();
        let cleared_json: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            cleared_json,
            json!({ "maxSteps": null, "reasoningEffort": null, "terminalShell": null, "autoCompactEnabled": true, "autoCompactThresholdPercent": 85 })
        );
        let names: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
