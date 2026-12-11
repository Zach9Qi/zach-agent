//! 敏感环境变量过滤与按终端角色区分的 PTY 环境变量构造（ADR-0012 / ADR-0026 第 2 节）。

use std::ffi::{OsStr, OsString};

use serde::{Deserialize, Serialize};

use crate::shell::{ResolvedShell, ShellKind, git_bash_root_from_exe, windows_join};

/// 终端会话角色：区分人类交互终端与 Agent 托管终端。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalRole {
    /// 人类自建交互终端：加载用户配置，不注入 `PAGER=cat`/`GIT_TERMINAL_PROMPT=0`。
    User,
    /// Agent 托管执行终端：隔离用户 rc，强制注入 `PAGER=cat`/`GIT_TERMINAL_PROMPT=0` 与抗伪造 OSC 633。
    Agent,
}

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

/// 所有真 PTY 终端统一覆盖的终端能力变量。
const SHARED_PTY_ENV: [(&str, &str); 2] = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")];

/// 真 PTY 终端一律剥离的旧非交互抑制变量（避免彩色与真终端能力被宿主环境意外关掉）。
const STRIPPED_NON_TTY_KEYS: [&str; 2] = ["CI", "NO_COLOR"];

/// 仅注入 `TerminalRole::Agent` 托管终端的非阻塞默认变量（ADR-0026 第 2 节）。
const AGENT_ONLY_ENV: [(&str, &str); 2] = [("PAGER", "cat"), ("GIT_TERMINAL_PROMPT", "0")];

/// 判断环境变量名是否命中敏感密钥模式（ASCII 大小写不敏感）。
#[must_use]
pub fn is_sensitive_env_key(key: &OsStr) -> bool {
    let upper = key.to_string_lossy().to_ascii_uppercase();
    SENSITIVE_ENV_SUBSTRINGS
        .iter()
        .any(|needle| upper.contains(needle))
}

fn key_matches_any(key: &OsStr, names: &[&str]) -> bool {
    let lossy = key.to_string_lossy();
    names.iter().any(|name| lossy.eq_ignore_ascii_case(name))
}

/// 按终端角色与 shell 快照构造脱敏后的 PTY 子进程环境变量列表。
///
/// - 两者均剔除全部敏感密钥环境变量，移除 `CI`/`NO_COLOR` 并注入 `TERM=xterm-256color`、`COLORTERM=truecolor`；
/// - 仅 `TerminalRole::Agent` 强制覆盖 `PAGER=cat`、`GIT_TERMINAL_PROMPT=0`；`TerminalRole::User` 保留用户原值；
/// - Git Bash 自动在 `PATH` 最前补齐 `<root>\usr\bin;<root>\mingw64\bin`。
#[must_use]
pub fn build_pty_env(
    role: TerminalRole,
    shell: &ResolvedShell,
    raw_env: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut sanitized: Vec<(OsString, OsString)> = raw_env
        .into_iter()
        .filter(|(key, _)| {
            if is_sensitive_env_key(key)
                || key_matches_any(key, &STRIPPED_NON_TTY_KEYS)
                || key_matches_any(key, &["TERM", "COLORTERM"])
            {
                return false;
            }
            if role == TerminalRole::Agent
                && key_matches_any(key, &["PAGER", "GIT_TERMINAL_PROMPT"])
            {
                return false;
            }
            true
        })
        .collect();

    for (key, val) in SHARED_PTY_ENV {
        sanitized.push((OsString::from(key), OsString::from(val)));
    }
    if role == TerminalRole::Agent {
        for (key, val) in AGENT_ONLY_ENV {
            sanitized.push((OsString::from(key), OsString::from(val)));
        }
    }

    if shell.kind == ShellKind::GitBash
        && let Some(root) = git_bash_root_from_exe(&shell.path)
    {
        prepend_git_bash_path(&mut sanitized, &root);
    }

    sanitized
}

fn prepend_git_bash_path(env: &mut Vec<(OsString, OsString)>, root: &str) {
    let mut existing_path: Option<OsString> = None;
    env.retain(|(key, val)| {
        if key.to_string_lossy().eq_ignore_ascii_case("PATH") {
            if !val.is_empty() {
                match existing_path.as_mut() {
                    Some(acc) => {
                        acc.push(";");
                        acc.push(val);
                    }
                    None => existing_path = Some(val.clone()),
                }
            }
            false
        } else {
            true
        }
    });

    let mut merged = OsString::new();
    merged.push(windows_join(root, r"usr\bin").into_os_string());
    merged.push(";");
    merged.push(windows_join(root, r"mingw64\bin").into_os_string());
    if let Some(old_path) = existing_path
        && !old_path.is_empty()
    {
        merged.push(";");
        merged.push(old_path);
    }
    env.push((OsString::from("PATH"), merged));
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};

    use super::{TerminalRole, build_pty_env, is_sensitive_env_key};
    use crate::shell::{ResolvedShell, ShellKind};

    fn env_val<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a str> {
        env.iter()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(name))
            .and_then(|(_, v)| v.to_str())
    }

    #[test]
    fn pty_env_strips_secrets_and_isolates_agent_only_overrides() {
        let raw: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), r"C:\Windows\System32".into()),
            ("ANTHROPIC_API_KEY".into(), "sk-ant-secret".into()),
            ("github_token".into(), "ghp_secret".into()),
            ("AWS_SECRET_ACCESS_KEY".into(), "aws-secret".into()),
            ("CI".into(), "true".into()),
            ("NO_COLOR".into(), "1".into()),
            ("TERM".into(), "dumb".into()),
            ("PAGER".into(), "less -R".into()),
            ("GIT_TERMINAL_PROMPT".into(), "1".into()),
            ("SAFE_FLAG".into(), "ok".into()),
        ];
        let pwsh = ResolvedShell::new(ShellKind::Pwsh, r"C:\Program Files\PowerShell\7\pwsh.exe");

        let agent_env = build_pty_env(TerminalRole::Agent, &pwsh, raw.clone());
        assert!(!is_sensitive_env_key(OsStr::new("SAFE_FLAG")));
        assert!(is_sensitive_env_key(OsStr::new("ANTHROPIC_API_KEY")));
        assert_eq!(env_val(&agent_env, "ANTHROPIC_API_KEY"), None);
        assert_eq!(env_val(&agent_env, "github_token"), None);
        assert_eq!(env_val(&agent_env, "AWS_SECRET_ACCESS_KEY"), None);
        assert_eq!(env_val(&agent_env, "CI"), None);
        assert_eq!(env_val(&agent_env, "NO_COLOR"), None);
        assert_eq!(env_val(&agent_env, "TERM"), Some("xterm-256color"));
        assert_eq!(env_val(&agent_env, "COLORTERM"), Some("truecolor"));
        assert_eq!(env_val(&agent_env, "PAGER"), Some("cat"));
        assert_eq!(env_val(&agent_env, "GIT_TERMINAL_PROMPT"), Some("0"));
        assert_eq!(env_val(&agent_env, "SAFE_FLAG"), Some("ok"));

        let user_env = build_pty_env(TerminalRole::User, &pwsh, raw);
        assert_eq!(env_val(&user_env, "ANTHROPIC_API_KEY"), None);
        assert_eq!(env_val(&user_env, "CI"), None);
        assert_eq!(env_val(&user_env, "NO_COLOR"), None);
        assert_eq!(env_val(&user_env, "TERM"), Some("xterm-256color"));
        assert_eq!(env_val(&user_env, "COLORTERM"), Some("truecolor"));
        // User 终端绝不覆盖或强制注入 PAGER=cat / GIT_TERMINAL_PROMPT=0
        assert_eq!(env_val(&user_env, "PAGER"), Some("less -R"));
        assert_eq!(env_val(&user_env, "GIT_TERMINAL_PROMPT"), Some("1"));

        // 当宿主原本未设置 PAGER / GIT_TERMINAL_PROMPT 时，User 终端也不得凭空注入。
        let minimal_user = build_pty_env(
            TerminalRole::User,
            &pwsh,
            vec![("PATH".into(), "/usr/bin".into())],
        );
        assert_eq!(env_val(&minimal_user, "PAGER"), None);
        assert_eq!(env_val(&minimal_user, "GIT_TERMINAL_PROMPT"), None);
    }

    #[test]
    fn pty_env_prepends_git_bash_usr_and_mingw_bins() {
        let git_bash = ResolvedShell::new(ShellKind::GitBash, r"C:\Program Files\Git\bin\bash.exe");
        let env = build_pty_env(
            TerminalRole::Agent,
            &git_bash,
            vec![("PATH".into(), r"C:\Windows\System32".into())],
        );
        assert_eq!(
            env_val(&env, "PATH"),
            Some(
                r"C:\Program Files\Git\usr\bin;C:\Program Files\Git\mingw64\bin;C:\Windows\System32"
            )
        );
    }
}
