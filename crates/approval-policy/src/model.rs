//! 审批策略引擎规则模型、配置与错误类型。

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use agent_core::{CoreError, RiskLevel, Tool, ToolHookDecision, ToolPolicyMetadata};
use command_guard::{CommandAnalysis, ShellSyntax};
use serde::{Deserialize, Serialize};
use workspace_sandbox::{PathCheckOutcome, SandboxError};

/// 默认自动识别的路径参数键清单（见 ADR-0009 第 3 节）。
pub const DEFAULT_PATH_ARG_KEYS: [&str; 10] = [
    "path",
    "file_path",
    "target_path",
    "cwd",
    "dir",
    "directory",
    "from",
    "to",
    "source",
    "destination",
];

/// 默认自动识别的命令参数键清单。
pub const DEFAULT_COMMAND_ARG_KEYS: [&str; 2] = ["command", "cmd"];

/// 策略引擎初始化或配置错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    /// 工作区根目录或额外授权目录不存在、不可规范化或不是目录。
    InvalidWorkspaceRoot { path: PathBuf, reason: String },
    /// 规则配置存在无效参数。
    InvalidConfig { message: String },
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWorkspaceRoot { path, reason } => {
                write!(f, "无效的工作区目录 `{}`: {reason}", path.display())
            }
            Self::InvalidConfig { message } => write!(f, "策略配置无效: {message}"),
        }
    }
}

impl std::error::Error for PolicyError {}

impl From<SandboxError> for PolicyError {
    fn from(value: SandboxError) -> Self {
        match value {
            SandboxError::InvalidWorkspaceRoot { path, reason } => {
                Self::InvalidWorkspaceRoot { path, reason }
            }
        }
    }
}

impl From<PolicyError> for CoreError {
    fn from(value: PolicyError) -> Self {
        Self::InvalidInput {
            message: value.to_string(),
        }
    }
}

/// 单条策略规则的执行效果，裁决优先级严格遵循 `Deny > Ask > Allow`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum PolicyEffect {
    Allow,
    Ask { risk_level: RiskLevel },
    Deny,
}

impl PolicyEffect {
    /// 构造指定风险等级的 `Ask` 效果。
    #[must_use]
    pub const fn ask(risk_level: RiskLevel) -> Self {
        Self::Ask { risk_level }
    }
}

/// 规则针对工作区路径边界的匹配条件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceBoundary {
    InsideWorkspace,
    OutsideWorkspace,
    #[default]
    Any,
}

/// 单条规则的匹配条件组合（所有非空条件按逻辑与同时成立）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RuleMatcher {
    /// 工具名称通配模式（支持 `*` / `?`；`None` 匹配任意工具）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// 工作区路径边界条件（默认 `Any`）。
    #[serde(default)]
    pub workspace_boundary: WorkspaceBoundary,
    /// 路径通配模式（支持 `*` / `?` / `**`，匹配工作区相对路径或规范化路径）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_pattern: Option<String>,
    /// 命令通配模式（支持 `*` / `?`，对拆解后的简单命令逐段匹配）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_pattern: Option<String>,
}

/// 一条可序列化的审批策略规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyRule {
    pub id: String,
    pub effect: PolicyEffect,
    pub matcher: RuleMatcher,
    pub reason: String,
}

/// 显式声明的路径受控工具规格。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathToolSpec {
    pub tool_name: String,
    /// 必须提供的路径参数键；缺失、非字符串、空串或含 `\0` 时一律拒绝。
    #[serde(default)]
    pub required_path_keys: Vec<String>,
    /// 可选路径参数键；存在且非 `null` 时校验，非法格式一律拒绝。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional_path_keys: Vec<String>,
}

impl PathToolSpec {
    /// 构造仅包含必需路径参数键的路径受控工具规格。
    #[must_use]
    pub fn required(
        tool_name: impl Into<String>,
        keys: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            tool_name: tool_name.into(),
            required_path_keys: keys.into_iter().map(Into::into).collect(),
            optional_path_keys: Vec::new(),
        }
    }

    /// 补充可选路径参数键。
    #[must_use]
    pub fn with_optional_keys(mut self, keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.optional_path_keys
            .extend(keys.into_iter().map(Into::into));
        self
    }
}

/// 显式声明的终端命令受控工具规格。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandToolSpec {
    pub tool_name: String,
    /// 承载命令字符串的必需参数键（例如 `"command"`）。
    pub command_key: String,
    /// 可选工作目录参数键（例如 `"cwd"`），存在时按路径边界校验。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional_cwd_key: Option<String>,
}

impl CommandToolSpec {
    /// 构造命令受控工具规格。
    #[must_use]
    pub fn new(tool_name: impl Into<String>, command_key: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            command_key: command_key.into(),
            optional_cwd_key: None,
        }
    }

    /// 声明该命令工具可选的 `cwd` 路径参数键。
    #[must_use]
    pub fn with_optional_cwd(mut self, cwd_key: impl Into<String>) -> Self {
        self.optional_cwd_key = Some(cwd_key.into());
        self
    }
}

const fn default_true() -> bool {
    true
}

const fn default_fallback_risk_level() -> RiskLevel {
    RiskLevel::Medium
}

const fn default_command_syntax() -> ShellSyntax {
    ShellSyntax::Posix
}

/// `ShellSyntax` 的 serde 适配（`command-guard` 零依赖，不派生 serde），序列化为 `posix` / `powerShell`。
mod command_syntax_serde {
    use command_guard::ShellSyntax;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        value: &ShellSyntax,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match value {
            ShellSyntax::Posix => "posix",
            ShellSyntax::PowerShell => "powerShell",
        })
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<ShellSyntax, D::Error> {
        match String::deserialize(deserializer)?.as_str() {
            "posix" => Ok(ShellSyntax::Posix),
            "powerShell" => Ok(ShellSyntax::PowerShell),
            other => Err(serde::de::Error::custom(format!("未知命令语法 `{other}`"))),
        }
    }
}

/// 审批策略引擎完整配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyConfig {
    pub workspace_root: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_allowed_roots: Vec<PathBuf>,
    #[serde(default)]
    pub rules: Vec<PolicyRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path_tools: Vec<PathToolSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command_tools: Vec<CommandToolSpec>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_metadata: BTreeMap<String, ToolPolicyMetadata>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub denied_path_patterns: Vec<String>,
    #[serde(default = "default_true")]
    pub inspect_default_path_keys: bool,
    #[serde(default = "default_true")]
    pub inspect_default_command_keys: bool,
    #[serde(default = "default_true")]
    pub enable_high_risk_command_baseline: bool,
    #[serde(default = "default_fallback_risk_level")]
    pub default_fallback_risk_level: RiskLevel,
    /// 真正执行命令的 shell 语法（ADR-0022 第 4 节）：为 `PowerShell` 且整条原始命令不满足保守判定时，
    /// 带 `command_pattern` 的 `Allow` 规则视为未命中；`Deny` / `Ask` 照常匹配。
    #[serde(default = "default_command_syntax", with = "command_syntax_serde")]
    pub command_syntax: ShellSyntax,
}

impl PolicyConfig {
    /// 以指定工作区根目录创建默认安全配置（默认开启高危命令基线与默认参数键检测）。
    #[must_use]
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            extra_allowed_roots: Vec::new(),
            rules: Vec::new(),
            path_tools: Vec::new(),
            command_tools: Vec::new(),
            tool_metadata: BTreeMap::new(),
            denied_path_patterns: Vec::new(),
            inspect_default_path_keys: true,
            inspect_default_command_keys: true,
            enable_high_risk_command_baseline: true,
            default_fallback_risk_level: RiskLevel::Medium,
            command_syntax: ShellSyntax::Posix,
        }
    }

    /// 设置真正执行命令的 shell 语法（宿主按每轮 shell 快照注入）。
    #[must_use]
    pub const fn with_command_syntax(mut self, syntax: ShellSyntax) -> Self {
        self.command_syntax = syntax;
        self
    }

    #[must_use]
    pub fn with_extra_allowed_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.extra_allowed_roots.push(root.into());
        self
    }

    #[must_use]
    pub fn with_extra_allowed_roots(mut self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        self.extra_allowed_roots.extend(roots);
        self
    }

    #[must_use]
    pub fn with_rule(mut self, rule: PolicyRule) -> Self {
        self.rules.push(rule);
        self
    }

    #[must_use]
    pub fn with_rules(mut self, rules: impl IntoIterator<Item = PolicyRule>) -> Self {
        self.rules.extend(rules);
        self
    }

    #[must_use]
    pub fn with_path_tool(mut self, spec: PathToolSpec) -> Self {
        self.path_tools.push(spec);
        self
    }

    #[must_use]
    pub fn with_command_tool(mut self, spec: CommandToolSpec) -> Self {
        self.command_tools.push(spec);
        self
    }

    /// 注册单个工具的声明式策略元数据（`declared == true` 时关闭默认猜键回退）。
    #[must_use]
    pub fn with_tool_metadata(
        mut self,
        tool_name: impl Into<String>,
        metadata: ToolPolicyMetadata,
    ) -> Self {
        self.tool_metadata.insert(tool_name.into(), metadata);
        self
    }

    /// 直接从 `agent_core::Tool` 读取工具名与 `Tool::policy_metadata()` 注册策略规格。
    #[must_use]
    pub fn with_tool(self, tool: &dyn Tool) -> Self {
        let name = tool.definition().name;
        let metadata = tool.policy_metadata();
        self.with_tool_metadata(name, metadata)
    }

    #[must_use]
    pub fn with_denied_path_pattern(mut self, pattern: impl Into<String>) -> Self {
        self.denied_path_patterns.push(pattern.into());
        self
    }
}

/// 单个路径参数的边界检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathArgCheck {
    pub arg_key: String,
    pub raw_value: Option<String>,
    pub outcome: PathCheckOutcome,
}

/// 策略引擎同步评估的结构化诊断输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub decision: ToolHookDecision,
    pub matched_rule_ids: Vec<String>,
    pub path_checks: Vec<PathArgCheck>,
    pub command_analysis: Option<CommandAnalysis>,
}
