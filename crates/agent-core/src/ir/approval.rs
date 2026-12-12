//! 审批模式、分级信任载荷、受控 Shell 种类与审批提示 IR。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 工具路径参数的读写访问类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathAccessKind {
    Read,
    Write,
}

/// 实际执行命令的 shell 种类（供命令语法裁决、持久化信任规则与终端模块共享）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShellKind {
    /// PowerShell 7（`pwsh.exe`）。
    Pwsh,
    /// Windows PowerShell 5.1（`powershell.exe`）。
    WindowsPowerShell,
    /// Windows Git Bash（Git for Windows `bin\bash.exe`）。
    GitBash,
    /// Unix `/bin/sh`。
    Sh,
    /// Unix `bash`。
    Bash,
    /// Unix `zsh`。
    Zsh,
}

impl ShellKind {
    /// 该 Shell 是否属于 PowerShell 语法族（否则为 POSIX shell 语法族）。
    #[must_use]
    pub const fn is_powershell(self) -> bool {
        matches!(self, Self::Pwsh | Self::WindowsPowerShell)
    }

    /// 面向模型与用户的显示名。
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Pwsh => "PowerShell 7",
            Self::WindowsPowerShell => "Windows PowerShell 5.1",
            Self::GitBash => "Git Bash",
            Self::Sh => "/bin/sh",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
        }
    }

    /// 写进英文工具描述的紧凑语法提示。
    #[must_use]
    pub const fn english_syntax_hint(self) -> &'static str {
        match self {
            Self::Pwsh => "PowerShell 7 syntax: ; or &&/||, env $env:NAME",
            Self::WindowsPowerShell => "PowerShell 5.1 syntax: ; (no &&/||), env $env:NAME",
            Self::GitBash => "Git Bash POSIX syntax: use forward slashes /",
            Self::Sh => "POSIX sh syntax",
            Self::Bash => "bash syntax",
            Self::Zsh => "zsh syntax",
        }
    }

    /// 写进工具描述的语法提示。
    #[must_use]
    pub const fn syntax_hint(self) -> &'static str {
        match self {
            Self::Pwsh => {
                "命令按 PowerShell 语法执行：语句用 `;` 分隔，支持 `&&`/`||`，环境变量写作 `$env:NAME`。"
            }
            Self::WindowsPowerShell => {
                "命令按 PowerShell 语法执行：语句用 `;` 分隔，不支持 `&&`/`||`（用 `if ($?) { ... }` 判断上一条是否成功），环境变量写作 `$env:NAME`。"
            }
            Self::GitBash => {
                "命令按 Git Bash（POSIX bash）语法执行：路径请使用正斜杠 `/`，不要用反斜杠转义 Windows 路径。"
            }
            Self::Sh => "命令按 POSIX sh 语法执行。",
            Self::Bash => "命令按 bash（POSIX 兼容）语法执行。",
            Self::Zsh => "命令按 zsh（POSIX 兼容）语法执行。",
        }
    }

    /// 是否支持内置 OSC 633 Shell Integration 提示符钩子。
    #[must_use]
    pub const fn supports_osc633_integration(self) -> bool {
        !matches!(self, Self::Sh)
    }
}

/// 会话级审批模式（未指定时默认使用 `auto_edit`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    ReadOnly,
    #[default]
    AutoEdit,
    FullAuto,
}

impl ApprovalMode {
    /// 返回与线协议及 SQLite 存储一致的蛇形字符串标识。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::AutoEdit => "auto_edit",
            Self::FullAuto => "full_auto",
        }
    }

    /// 解析存储或配置中的审批模式字符串。
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "read_only" => Some(Self::ReadOnly),
            "auto_edit" => Some(Self::AutoEdit),
            "full_auto" => Some(Self::FullAuto),
            _ => None,
        }
    }
}

/// 审批“记住”规则的作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RememberScope {
    Session,
    Workspace,
}

/// 单一真相源定义的“记住”授权载荷。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RememberPayload {
    CommandPrefix {
        shell: ShellKind,
        prefix: Vec<String>,
    },
    ExternalDirectory {
        canonical_dir: PathBuf,
        access: PathAccessKind,
    },
    Tool {
        tool_name: String,
    },
}

/// 审批卡片展示给用户的单个“记住”授权选项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberOption {
    pub option_id: String,
    pub label: String,
    pub payload: RememberPayload,
}

/// 由 `approval-policy` 构造、经事件广播并在卡片与宿主之间传递的单一审批提示载体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPrompt {
    pub tool_use_id: String,
    pub tool_name: String,
    pub reason: String,
    #[serde(default)]
    pub remember_options: Vec<RememberOption>,
}

/// 向人工或上层宿主发起的工具执行审批请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub session_id: String,
    pub step_index: u32,
    pub prompt: ApprovalPrompt,
    pub arguments: Value,
}

/// 审批处理结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approve,
    Deny { reason: Option<String> },
}
