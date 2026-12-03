//! 子进程环境变量敏感键过滤与非交互默认变量构造。

use std::ffi::{OsStr, OsString};

/// 按 ADR-0012 第 2 节剔除的敏感环境变量名子串（ASCII 大小写不敏感）。
const SENSITIVE_ENV_SUBSTRINGS: [&str; 8] = [
    "API_KEY",
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "CREDENTIAL",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
];

/// 强制写入子进程的非交互式环境变量。
const FORCED_NON_INTERACTIVE_ENV: [(&str, &str); 4] = [
    ("CI", "true"),
    ("TERM", "dumb"),
    ("NO_COLOR", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
];

/// 判断环境变量名是否命中敏感密钥模式（ASCII 大小写不敏感）。
#[must_use]
pub(crate) fn is_sensitive_env_key(key: &OsStr) -> bool {
    let upper = key.to_string_lossy().to_ascii_uppercase();
    SENSITIVE_ENV_SUBSTRINGS
        .iter()
        .any(|needle| upper.contains(needle))
}

fn is_forced_non_interactive_key(key: &OsStr) -> bool {
    let lossy = key.to_string_lossy();
    FORCED_NON_INTERACTIVE_ENV
        .iter()
        .any(|(forced_key, _)| lossy.eq_ignore_ascii_case(forced_key))
}

/// 从原始继承环境变量迭代器构造过滤后的干净子进程环境，并强制注入非交互变量。
#[must_use]
pub(crate) fn build_sanitized_env(
    raw_env: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut sanitized: Vec<(OsString, OsString)> = raw_env
        .into_iter()
        .filter(|(key, _)| !is_sensitive_env_key(key) && !is_forced_non_interactive_key(key))
        .collect();

    for (key, val) in FORCED_NON_INTERACTIVE_ENV {
        sanitized.push((OsString::from(key), OsString::from(val)));
    }
    sanitized
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};

    use super::{build_sanitized_env, is_sensitive_env_key};

    #[test]
    fn sensitive_env_keys_are_detected_ascii_case_insensitively() {
        for blocked in [
            "ANTHROPIC_API_KEY",
            "openai_api_key",
            "MY_SECRET_TOKEN",
            "client_secret",
            "GITHUB_TOKEN",
            "db_password",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "AWS_ACCESS_KEY_ID",
            "aws_secret_access_key",
            "AWS_SESSION_TOKEN",
        ] {
            assert!(
                is_sensitive_env_key(OsStr::new(blocked)),
                "敏感键 `{blocked}` 必须被过滤"
            );
        }

        for allowed in ["PATH", "HOME", "USERPROFILE", "SAFE_APP_FLAG", "RUST_LOG"] {
            assert!(
                !is_sensitive_env_key(OsStr::new(allowed)),
                "常规键 `{allowed}` 不应误杀"
            );
        }
    }

    #[test]
    fn sanitized_env_strips_secrets_and_enforces_non_interactive_overrides() {
        let input: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), "/usr/bin".into()),
            ("ANTHROPIC_API_KEY".into(), "sk-ant-123".into()),
            ("OPENAI_API_KEY".into(), "sk-openai-456".into()),
            ("my_secret_token".into(), "tok-789".into()),
            ("AWS_SECRET_ACCESS_KEY".into(), "aws-sec".into()),
            ("CI".into(), "false".into()),
            ("term".into(), "xterm-256color".into()),
            ("NO_COLOR".into(), "0".into()),
            ("GIT_TERMINAL_PROMPT".into(), "1".into()),
            ("SAFE_FLAG".into(), "ok".into()),
        ];

        let sanitized = build_sanitized_env(input);
        let has_key = |target: &str| {
            sanitized
                .iter()
                .any(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(target))
        };
        let get_val = |target: &str| {
            sanitized
                .iter()
                .find(|(k, _)| k == OsStr::new(target))
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };

        assert!(!has_key("ANTHROPIC_API_KEY"));
        assert!(!has_key("OPENAI_API_KEY"));
        assert!(!has_key("my_secret_token"));
        assert!(!has_key("AWS_SECRET_ACCESS_KEY"));

        assert_eq!(get_val("PATH").as_deref(), Some("/usr/bin"));
        assert_eq!(get_val("SAFE_FLAG").as_deref(), Some("ok"));
        assert_eq!(get_val("CI").as_deref(), Some("true"));
        assert_eq!(get_val("TERM").as_deref(), Some("dumb"));
        assert_eq!(get_val("NO_COLOR").as_deref(), Some("1"));
        assert_eq!(get_val("GIT_TERMINAL_PROMPT").as_deref(), Some("0"));

        // 确保非交互键不重复残留旧值
        let term_count = sanitized
            .iter()
            .filter(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("TERM"))
            .count();
        assert_eq!(term_count, 1);
    }
}
