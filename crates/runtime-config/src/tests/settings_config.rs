use std::fs;
use std::path::Path;

use agent_core::DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT;
use runtime_dto::{IpcErrorCode, ReasoningEffortDto, TerminalShellPreferenceDto};
use serde_json::{Value, json};

use crate::settings_config::{
    AppSettingsConfig, is_valid_preset_slug, load_settings_config_or_default,
    save_settings_config_atomic, validate_auto_compact_threshold_percent,
    validate_default_preset_id, validate_max_steps, validate_universal_reasoning_effort,
};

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
            default_reasoning_effort: Some(ReasoningEffortDto::High),
            terminal_shell: None,
            auto_compact_enabled: true,
            auto_compact_threshold_percent: DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT,
            default_preset_id: None,
            external_instructions_enabled: true,
            extended_prompt_cache_ttl: false,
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
    assert_eq!(validate_default_preset_id(None).unwrap(), None);
    for valid_slug in ["a", "0", "code-assistant", "rust_dev-2", &"a".repeat(64)] {
        assert!(is_valid_preset_slug(valid_slug));
        assert_eq!(
            validate_default_preset_id(Some(valid_slug))
                .unwrap()
                .as_deref(),
            Some(valid_slug)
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
                default_reasoning_effort: Some(bad_effort),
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
    let too_long_slug = "a".repeat(65);
    for bad_slug in [
        "",
        "   ",
        " code-assistant",
        "code-assistant ",
        "Code-Assistant",
        "-leading-dash",
        "_leading_underscore",
        "../evil",
        "a/b",
        "my preset",
        "con",
        "nul",
        "prn",
        "aux",
        "com1",
        "lpt9",
        too_long_slug.as_str(),
    ] {
        assert!(
            !is_valid_preset_slug(bad_slug),
            "非法 slug 不得通过：{bad_slug:?}"
        );
        assert_eq!(
            validate_default_preset_id(Some(bad_slug)).unwrap_err().code,
            IpcErrorCode::InvalidInput
        );
        assert_invalid_save(
            &path,
            &AppSettingsConfig {
                default_preset_id: Some(bad_slug.to_owned()),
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
            r#"{"maxSteps": 25, "defaultReasoningEffort": "low", "terminalShell": "gitBash", "autoCompactEnabled": false, "autoCompactThresholdPercent": 65, "defaultPresetId": "code-assistant", "externalInstructionsEnabled": false, "extendedPromptCacheTtl": true}"#.to_owned(),
            AppSettingsConfig {
                max_steps: Some(25),
                default_reasoning_effort: Some(ReasoningEffortDto::Low),
                terminal_shell: Some(TerminalShellPreferenceDto::GitBash),
                auto_compact_enabled: false,
                auto_compact_threshold_percent: 65,
                default_preset_id: Some("code-assistant".to_owned()),
                external_instructions_enabled: false,
                extended_prompt_cache_ttl: true,
            },
        ),
        // 缺失新字段时，defaultPresetId 回落 None，externalInstructionsEnabled 回落 true，extendedPromptCacheTtl 回落 false。
        (
            r#"{"maxSteps": 25, "defaultReasoningEffort": "low", "terminalShell": "gitBash", "autoCompactEnabled": false, "autoCompactThresholdPercent": 65}"#.to_owned(),
            AppSettingsConfig {
                max_steps: Some(25),
                default_reasoning_effort: Some(ReasoningEffortDto::Low),
                terminal_shell: Some(TerminalShellPreferenceDto::GitBash),
                auto_compact_enabled: false,
                auto_compact_threshold_percent: 65,
                default_preset_id: None,
                external_instructions_enabled: true,
                extended_prompt_cache_ttl: false,
            },
        ),
        (
            r#"{"defaultReasoningEffort": null}"#.to_owned(),
            AppSettingsConfig {
                default_reasoning_effort: None,
                ..Default::default()
            },
        ),
        ("{}".to_owned(), AppSettingsConfig::default()),
        (
            r#"{"maxSteps": 12}"#.to_owned(),
            AppSettingsConfig {
                max_steps: Some(12),
                ..Default::default()
            },
        ),
        (r#"{"maxSteps": 0}"#.to_owned(), AppSettingsConfig::default()),
        (
            r#"{"maxSteps": 5000}"#.to_owned(),
            AppSettingsConfig::default(),
        ),
        // 单协议思考强度值清洗为默认 high，不波及同文件其余有效字段。
        (
            r#"{"maxSteps": 12, "defaultReasoningEffort": "none"}"#.to_owned(),
            AppSettingsConfig {
                max_steps: Some(12),
                default_reasoning_effort: Some(ReasoningEffortDto::High),
                ..Default::default()
            },
        ),
        (
            r#"{"maxSteps": 12, "defaultReasoningEffort": "minimal"}"#.to_owned(),
            AppSettingsConfig {
                max_steps: Some(12),
                default_reasoning_effort: Some(ReasoningEffortDto::High),
                ..Default::default()
            },
        ),
    ];
    for (raw, expected) in &cases {
        assert_load(&path, raw, expected);
    }
    for bad_shell in ["cmd", "sh", "fish"] {
        let raw = format!(
            r#"{{"maxSteps": 40, "defaultReasoningEffort": "high", "terminalShell": "{bad_shell}"}}"#
        );
        assert_load(
            &path,
            &raw,
            &AppSettingsConfig {
                max_steps: Some(40),
                default_reasoning_effort: Some(ReasoningEffortDto::High),
                ..Default::default()
            },
        );
    }
    for bad_pct in [0u64, 49, 86, 255, 300] {
        let raw = format!(
            r#"{{"maxSteps": 40, "defaultReasoningEffort": "high", "terminalShell": "pwsh", "autoCompactEnabled": false, "autoCompactThresholdPercent": {bad_pct}}}"#
        );
        assert_load(
            &path,
            &raw,
            &AppSettingsConfig {
                max_steps: Some(40),
                default_reasoning_effort: Some(ReasoningEffortDto::High),
                terminal_shell: Some(TerminalShellPreferenceDto::Pwsh),
                auto_compact_enabled: false,
                auto_compact_threshold_percent: 85,
                default_preset_id: None,
                external_instructions_enabled: true,
                extended_prompt_cache_ttl: false,
            },
        );
    }
    // 非法空白或非 slug 的 defaultPresetId 清洗为 None，不波及同文件其余有效字段。
    for bad_slug in ["", "   ", "My Preset", "../evil", "con", "UpperCase"] {
        let raw = format!(
            r#"{{"maxSteps": 40, "defaultPresetId": "{bad_slug}", "externalInstructionsEnabled": false}}"#
        );
        assert_load(
            &path,
            &raw,
            &AppSettingsConfig {
                max_steps: Some(40),
                default_preset_id: None,
                external_instructions_enabled: false,
                ..Default::default()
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
        // 旧键 reasoningEffort 属于未知字段，整文件回退默认配置（含 defaultReasoningEffort: "high"）。
        r#"{"maxSteps": 25, "reasoningEffort": "low"}"#,
        r#"{"activeProfileId": "anthropic", "profiles": [], "maxSteps": 25}"#,
        "[]",
        "123",
        r#""hello""#,
        "null",
        r#"{"maxSteps": -1}"#,
        r#"{"maxSteps": "25"}"#,
        r#"{"defaultReasoningEffort": "invalid_tier"}"#,
        r#"{"maxSteps": 40, "terminalShell": 123}"#,
        r#"{"autoCompactThresholdPercent": -1}"#,
        r#"{"autoCompactThresholdPercent": "85"}"#,
        r#"{"autoCompactThresholdPercent": null}"#,
        r#"{"autoCompactEnabled": "true"}"#,
        r#"{"defaultPresetId": 123}"#,
        r#"{"externalInstructionsEnabled": "false"}"#,
        r#"{"externalInstructionsEnabled": null}"#,
        r#"{"extendedPromptCacheTtl": "true"}"#,
        r#"{"extendedPromptCacheTtl": null}"#,
        r#"{"maxSteps": 40, "attachmentRetentionDays": 30}"#,
    ] {
        assert_load(&path, bad_raw, &AppSettingsConfig::default());
    }

    let cfg = AppSettingsConfig {
        max_steps: Some(40),
        default_reasoning_effort: Some(ReasoningEffortDto::XHigh),
        terminal_shell: Some(TerminalShellPreferenceDto::Pwsh),
        auto_compact_enabled: false,
        auto_compact_threshold_percent: 70,
        default_preset_id: Some("code-assistant".to_owned()),
        external_instructions_enabled: false,
        extended_prompt_cache_ttl: true,
    };
    save_settings_config_atomic(&path, &cfg).unwrap();
    let disk_json: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        disk_json,
        json!({
            "maxSteps": 40,
            "defaultReasoningEffort": "xhigh",
            "terminalShell": "pwsh",
            "autoCompactEnabled": false,
            "autoCompactThresholdPercent": 70,
            "defaultPresetId": "code-assistant",
            "externalInstructionsEnabled": false,
            "extendedPromptCacheTtl": true
        })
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
    let cleared_json: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        cleared_json,
        json!({
            "maxSteps": null,
            "defaultReasoningEffort": "high",
            "terminalShell": null,
            "autoCompactEnabled": true,
            "autoCompactThresholdPercent": 85,
            "defaultPresetId": null,
            "externalInstructionsEnabled": true,
            "extendedPromptCacheTtl": false
        })
    );
    let names: Vec<String> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["settings.json"]);
    let _ = fs::remove_dir_all(&dir);
}
