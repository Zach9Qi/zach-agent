//! 仅在 `ts-export` feature 下启用的 `agent-core` 代理导出层（ADR-0029 第 3 节）。
//!
//! 为防止微内核 `agent-core` 引入 `ts-rs` 依赖，所有嵌入 `runtime-dto` 的 `agent-core` 类型
//! 统一在此声明镜像代理，并以编译期穷举 `From` 与全变体 `serde_json::to_value` 线协议等价单测锁死同步。

use std::path::PathBuf;

use agent_core::{
    ApprovalMode, PathAccessKind, RememberOption, RememberPayload, RememberScope, ShellKind,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::terminal::TerminalShellKindDto;

/// `agent_core::ShellKind` 的 `ts-rs` 导出代理，与 `TerminalShellKindDto` 共享 `TerminalShellKind` 契约名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "TerminalShellKind")]
pub(crate) enum ShellKindProxy {
    Pwsh,
    WindowsPowerShell,
    GitBash,
    Sh,
    Bash,
    Zsh,
}

impl From<ShellKind> for ShellKindProxy {
    fn from(value: ShellKind) -> Self {
        match value {
            ShellKind::Pwsh => Self::Pwsh,
            ShellKind::WindowsPowerShell => Self::WindowsPowerShell,
            ShellKind::GitBash => Self::GitBash,
            ShellKind::Sh => Self::Sh,
            ShellKind::Bash => Self::Bash,
            ShellKind::Zsh => Self::Zsh,
        }
    }
}

/// `agent_core::ApprovalMode` 的 `ts-rs` 导出代理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename = "ApprovalMode", export_to = "common/")]
pub(crate) enum ApprovalModeProxy {
    ReadOnly,
    AutoEdit,
    FullAuto,
}

impl From<ApprovalMode> for ApprovalModeProxy {
    fn from(value: ApprovalMode) -> Self {
        match value {
            ApprovalMode::ReadOnly => Self::ReadOnly,
            ApprovalMode::AutoEdit => Self::AutoEdit,
            ApprovalMode::FullAuto => Self::FullAuto,
        }
    }
}

/// `agent_core::PathAccessKind` 的 `ts-rs` 导出代理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename = "PathAccessKind", export_to = "common/")]
pub(crate) enum PathAccessKindProxy {
    Read,
    Write,
}

impl From<PathAccessKind> for PathAccessKindProxy {
    fn from(value: PathAccessKind) -> Self {
        match value {
            PathAccessKind::Read => Self::Read,
            PathAccessKind::Write => Self::Write,
        }
    }
}

/// `agent_core::RememberScope` 的 `ts-rs` 导出代理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename = "RememberScope", export_to = "common/")]
pub(crate) enum RememberScopeProxy {
    Session,
    Workspace,
}

impl From<RememberScope> for RememberScopeProxy {
    fn from(value: RememberScope) -> Self {
        match value {
            RememberScope::Session => Self::Session,
            RememberScope::Workspace => Self::Workspace,
        }
    }
}

/// `agent_core::RememberPayload` 的 `ts-rs` 导出代理。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export, rename = "RememberPayload", export_to = "common/")]
pub(crate) enum RememberPayloadProxy {
    CommandPrefix {
        #[ts(as = "TerminalShellKindDto")]
        shell: ShellKindProxy,
        prefix: Vec<String>,
    },
    ExternalDirectory {
        #[ts(type = "string")]
        canonical_dir: PathBuf,
        access: PathAccessKindProxy,
    },
    Tool {
        tool_name: String,
    },
}

impl From<RememberPayload> for RememberPayloadProxy {
    fn from(value: RememberPayload) -> Self {
        match value {
            RememberPayload::CommandPrefix { shell, prefix } => Self::CommandPrefix {
                shell: ShellKindProxy::from(shell),
                prefix,
            },
            RememberPayload::ExternalDirectory {
                canonical_dir,
                access,
            } => Self::ExternalDirectory {
                canonical_dir,
                access: PathAccessKindProxy::from(access),
            },
            RememberPayload::Tool { tool_name } => Self::Tool { tool_name },
        }
    }
}

/// `agent_core::RememberOption` 的 `ts-rs` 导出代理。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "RememberOption", export_to = "common/")]
pub(crate) struct RememberOptionProxy {
    pub option_id: String,
    pub label: String,
    pub payload: RememberPayloadProxy,
}

impl From<RememberOption> for RememberOptionProxy {
    fn from(value: RememberOption) -> Self {
        Self {
            option_id: value.option_id,
            label: value.label,
            payload: RememberPayloadProxy::from(value.payload),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use agent_core::{
        ApprovalMode, PathAccessKind, RememberOption, RememberPayload, RememberScope, SecretString,
        ShellKind,
    };
    use serde::Serialize;
    use serde_json::{json, to_value};
    use ts_rs::TS;

    use crate::terminal::TerminalShellKindDto;

    use super::{
        ApprovalModeProxy, PathAccessKindProxy, RememberOptionProxy, RememberPayloadProxy,
        RememberScopeProxy, ShellKindProxy,
    };

    fn assert_wire_eq<Core, Proxy>(core_val: Core)
    where
        Core: Serialize,
        Proxy: From<Core> + Serialize,
    {
        let core_json = to_value(&core_val).expect("序列化 core 类型失败");
        let proxy_val = Proxy::from(core_val);
        let proxy_json = to_value(&proxy_val).expect("序列化 proxy 类型失败");
        assert_eq!(core_json, proxy_json);
    }

    #[test]
    fn shell_kind_proxy_matches_core_and_terminal_dto_wire_protocol() {
        let all = [
            ShellKind::Pwsh,
            ShellKind::WindowsPowerShell,
            ShellKind::GitBash,
            ShellKind::Sh,
            ShellKind::Bash,
            ShellKind::Zsh,
        ];
        for kind in all {
            assert_wire_eq::<ShellKind, ShellKindProxy>(kind);
            assert_wire_eq::<ShellKind, TerminalShellKindDto>(kind);
        }
        assert_eq!(
            ShellKindProxy::inline(&ts_rs::Config::default()),
            TerminalShellKindDto::inline(&ts_rs::Config::default()),
            "ShellKindProxy 与 TerminalShellKindDto 产出的 TS 联合类型必须逐字一致"
        );
    }

    #[test]
    fn approval_mode_path_access_and_remember_scope_proxies_match_core_wire_protocol() {
        for mode in [
            ApprovalMode::ReadOnly,
            ApprovalMode::AutoEdit,
            ApprovalMode::FullAuto,
        ] {
            assert_wire_eq::<ApprovalMode, ApprovalModeProxy>(mode);
        }
        for access in [PathAccessKind::Read, PathAccessKind::Write] {
            assert_wire_eq::<PathAccessKind, PathAccessKindProxy>(access);
        }
        for scope in [RememberScope::Session, RememberScope::Workspace] {
            assert_wire_eq::<RememberScope, RememberScopeProxy>(scope);
        }
    }

    #[test]
    fn remember_payload_and_option_proxies_match_core_wire_protocol_for_all_variants() {
        let payloads = [
            RememberPayload::CommandPrefix {
                shell: ShellKind::Pwsh,
                prefix: vec!["cargo".to_owned(), "test".to_owned()],
            },
            RememberPayload::CommandPrefix {
                shell: ShellKind::WindowsPowerShell,
                prefix: vec!["git".to_owned(), "status".to_owned()],
            },
            RememberPayload::CommandPrefix {
                shell: ShellKind::GitBash,
                prefix: vec!["ls".to_owned()],
            },
            RememberPayload::CommandPrefix {
                shell: ShellKind::Sh,
                prefix: vec!["pwd".to_owned()],
            },
            RememberPayload::CommandPrefix {
                shell: ShellKind::Bash,
                prefix: vec!["cat".to_owned()],
            },
            RememberPayload::CommandPrefix {
                shell: ShellKind::Zsh,
                prefix: vec!["rg".to_owned()],
            },
            RememberPayload::ExternalDirectory {
                canonical_dir: PathBuf::from("/workspace/extra"),
                access: PathAccessKind::Read,
            },
            RememberPayload::ExternalDirectory {
                canonical_dir: PathBuf::from("C:/repo/shared"),
                access: PathAccessKind::Write,
            },
            RememberPayload::Tool {
                tool_name: "read".to_owned(),
            },
        ];

        for (idx, payload) in payloads.into_iter().enumerate() {
            assert_wire_eq::<RememberPayload, RememberPayloadProxy>(payload.clone());
            let option = RememberOption {
                option_id: format!("opt-{idx}"),
                label: format!("记住选项 {idx}"),
                payload,
            };
            assert_wire_eq::<RememberOption, RememberOptionProxy>(option);
        }
    }

    #[test]
    fn secret_string_deserializes_as_plain_json_string() {
        let parsed: SecretString =
            serde_json::from_value(json!("sk-test-wire-secret")).expect("字符串应反序列化成功");
        assert_eq!(parsed.expose(), "sk-test-wire-secret");

        let opt_null: Option<SecretString> =
            serde_json::from_value(json!(null)).expect("null 应反序列化为 None");
        assert!(opt_null.is_none());

        assert!(
            serde_json::from_value::<SecretString>(json!(12345)).is_err(),
            "非字符串 JSON 不得反序列化为 SecretString"
        );
    }
}
