//! 通用运行偏好配置管理与原子落盘（`settings.json`，契约见 ADR-0021 第 1 节与 ADR-0022 第 7 节）。
//!
//! 约束：
//! - 缺失、损坏、含未知字段或非对象 JSON 时回退默认 `{ maxSteps: null, reasoningEffort: null, terminalShell: null }`；
//! - 加载路径中越界的 `maxSteps`、非跨协议通用档位的 `reasoningEffort` 与未知 `terminalShell` 字符串分别重置为 `None`，
//!   不报错也不触发整个配置不可用。

use std::fs;
use std::path::Path;

use agent_core::{ReasoningEffort, UNIVERSAL_REASONING_EFFORTS};
use serde::{Deserialize, Serialize};

use crate::config_store::{SETTINGS_CONFIG_FILENAME, write_json_atomic};
use crate::dto::{IpcError, ReasoningEffortDto, TerminalShellPreferenceDto};

/// 单轮最大执行步数允许最小值（ADR-0014 决策 7）。
pub const MIN_MAX_STEPS: u32 = 1;

/// 单轮最大执行步数允许最大值（ADR-0014 决策 7）。
pub const MAX_MAX_STEPS: u32 = 1_000;

/// 落盘至 `settings.json` 的通用运行偏好配置。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppSettingsConfig {
    #[serde(default)]
    pub max_steps: Option<u32>,
    #[serde(default)]
    pub reasoning_effort: Option<ReasoningEffortDto>,
    #[serde(default)]
    pub terminal_shell: Option<TerminalShellPreferenceDto>,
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

/// 校验完整 `AppSettingsConfig` 并返回归一化副本。
pub fn validate_app_settings_config(
    config: &AppSettingsConfig,
) -> Result<AppSettingsConfig, IpcError> {
    let max_steps = validate_max_steps(config.max_steps)?;
    let reasoning_effort = validate_universal_reasoning_effort(config.reasoning_effort)?;
    Ok(AppSettingsConfig {
        max_steps,
        reasoning_effort,
        terminal_shell: config.terminal_shell,
    })
}

/// 在磁盘加载路径清理越界或非通用档位的可选字段（重置为 `None`），防止仅因取值不合法触发整文件回退。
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
}

/// 从磁盘加载 `settings.json`；文件不存在、损坏、含未知字段或非对象时回退默认配置。
///
/// 越界的 `maxSteps`、非通用 `reasoningEffort` 与未知 `terminalShell` 字符串在加载期分别重置为 `None` 且不报错。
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
    use crate::dto::IpcErrorCode;
    use serde_json::{Value, json};

    #[test]
    fn defaults_and_missing_file_load_unbounded_max_steps() {
        let dir = std::env::temp_dir().join(format!(
            "zach-agent-settings-default-{}",
            std::process::id()
        ));
        let path = dir.join("settings.json");
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(
            AppSettingsConfig::default(),
            AppSettingsConfig {
                max_steps: None,
                reasoning_effort: None,
                terminal_shell: None,
            }
        );
        assert_eq!(
            load_settings_config_or_default(&path),
            AppSettingsConfig::default()
        );
        assert!(!path.exists(), "读取缺失 settings.json 不得创建文件");
    }

    #[test]
    fn validates_max_steps_bounds_and_rejects_invalid_save_without_disk_write() {
        let dir = std::env::temp_dir().join(format!(
            "zach-agent-settings-validate-{}",
            std::process::id()
        ));
        let path = dir.join("settings.json");
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(validate_max_steps(None).unwrap(), None);
        assert_eq!(validate_max_steps(Some(1)).unwrap(), Some(1));
        assert_eq!(validate_max_steps(Some(1000)).unwrap(), Some(1000));
        assert_eq!(
            validate_max_steps(Some(0)).unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            validate_max_steps(Some(1001)).unwrap_err().code,
            IpcErrorCode::InvalidInput
        );

        for bad in [0u32, 1001] {
            let err = save_settings_config_atomic(
                &path,
                &AppSettingsConfig {
                    max_steps: Some(bad),
                    reasoning_effort: None,
                    terminal_shell: None,
                },
            )
            .expect_err("越界 maxSteps 保存必须返回 INVALID_INPUT");
            assert_eq!(err.code, IpcErrorCode::InvalidInput);
        }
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
        for unsupported in [ReasoningEffortDto::Off, ReasoningEffortDto::Minimal] {
            let err = save_settings_config_atomic(
                &path,
                &AppSettingsConfig {
                    max_steps: None,
                    reasoning_effort: Some(unsupported),
                    terminal_shell: None,
                },
            )
            .expect_err("非通用推理强度保存必须返回 INVALID_INPUT");
            assert_eq!(err.code, IpcErrorCode::InvalidInput);
        }
        assert!(!path.exists(), "校验失败不得创建 settings.json");
    }

    #[test]
    fn loads_valid_sanitizes_out_of_range_and_falls_back_on_corrupt_unknown_or_non_object() {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-settings-load-{}", std::process::id()));
        let path = dir.join("settings.json");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(
            &path,
            r#"{"maxSteps": 25, "reasoningEffort": "high", "terminalShell": "gitBash"}"#,
        )
        .unwrap();
        assert_eq!(
            load_settings_config_or_default(&path),
            AppSettingsConfig {
                max_steps: Some(25),
                reasoning_effort: Some(ReasoningEffortDto::High),
                terminal_shell: Some(TerminalShellPreferenceDto::GitBash),
            }
        );

        fs::write(&path, "{}").unwrap();
        assert_eq!(
            load_settings_config_or_default(&path),
            AppSettingsConfig {
                max_steps: None,
                reasoning_effort: None,
                terminal_shell: None,
            }
        );

        // 越界步数、非通用档位与未知 terminalShell 字符串加载时分别归 null，不报错且保留其余有效字段（T-068 A5）。
        for out_of_range in [r#"{"maxSteps": 0}"#, r#"{"maxSteps": 5000}"#] {
            fs::write(&path, out_of_range).unwrap();
            assert_eq!(
                load_settings_config_or_default(&path),
                AppSettingsConfig {
                    max_steps: None,
                    reasoning_effort: None,
                    terminal_shell: None,
                }
            );
        }
        for non_universal in [
            r#"{"maxSteps": 12, "reasoningEffort": "none"}"#,
            r#"{"maxSteps": 12, "reasoningEffort": "minimal"}"#,
        ] {
            fs::write(&path, non_universal).unwrap();
            assert_eq!(
                load_settings_config_or_default(&path),
                AppSettingsConfig {
                    max_steps: Some(12),
                    reasoning_effort: None,
                    terminal_shell: None,
                }
            );
        }
        for unknown_shell in [
            r#"{"maxSteps": 40, "reasoningEffort": "high", "terminalShell": "cmd"}"#,
            r#"{"maxSteps": 40, "reasoningEffort": "high", "terminalShell": "sh"}"#,
            r#"{"maxSteps": 40, "reasoningEffort": "high", "terminalShell": "fish"}"#,
        ] {
            fs::write(&path, unknown_shell).unwrap();
            assert_eq!(
                load_settings_config_or_default(&path),
                AppSettingsConfig {
                    max_steps: Some(40),
                    reasoning_effort: Some(ReasoningEffortDto::High),
                    terminal_shell: None,
                },
                "未知 terminalShell 字符串必须归 null 且保留 maxSteps/reasoningEffort：{unknown_shell}"
            );
        }

        // 损坏 JSON、未知字段、非对象或类型错误均回退默认。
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
        ] {
            fs::write(&path, bad_raw).unwrap();
            assert_eq!(
                load_settings_config_or_default(&path),
                AppSettingsConfig {
                    max_steps: None,
                    reasoning_effort: None,
                    terminal_shell: None,
                },
                "非法内容应回退默认：{bad_raw}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_save_writes_expected_json_and_leaves_only_target_file() {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-settings-atomic-{}", std::process::id()));
        let path = dir.join("deep").join("settings.json");
        let _ = fs::remove_dir_all(&dir);

        let cfg = AppSettingsConfig {
            max_steps: Some(40),
            reasoning_effort: Some(ReasoningEffortDto::XHigh),
            terminal_shell: Some(TerminalShellPreferenceDto::Pwsh),
        };
        save_settings_config_atomic(&path, &cfg).unwrap();

        let disk_json: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            disk_json,
            json!({ "maxSteps": 40, "reasoningEffort": "xhigh", "terminalShell": "pwsh" })
        );
        assert_eq!(load_settings_config_or_default(&path), cfg);

        save_settings_config_atomic(
            &path,
            &AppSettingsConfig {
                max_steps: None,
                reasoning_effort: None,
                terminal_shell: None,
            },
        )
        .unwrap();
        let cleared_json: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            cleared_json,
            json!({ "maxSteps": null, "reasoningEffort": null, "terminalShell": null })
        );
        assert_eq!(
            load_settings_config_or_default(&path),
            AppSettingsConfig {
                max_steps: None,
                reasoning_effort: None,
                terminal_shell: None,
            }
        );

        let names: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
