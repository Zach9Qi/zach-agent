//! `approval-policy` 领域配置模型、信任表查询 SPI 与构造错误定义。

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{ApprovalMode, PathAccessKind, ShellKind};
use workspace_sandbox::SandboxError;

/// 第 5 步“记住”规则查询接口（由运行期 `SessionTrust` + `WorkspaceTrust` 联合视图实现）。
pub trait TrustLookup: Send + Sync {
    /// 查询给定 Shell 与安全前缀是否已记为信任命令。
    fn has_command_prefix(&self, shell: ShellKind, prefix: &[String]) -> bool;

    /// 查询已解析外部路径是否在已记住外部目录信任范围内（`Write` 满足 `Read` 与 `Write`，`Read` 仅满足 `Read`）。
    fn allows_external_dir(&self, canonical_path: &Path, access: PathAccessKind) -> bool;

    /// 查询纯工具是否已按工具名记为信任工具。
    fn allows_tool(&self, tool_name: &str) -> bool;
}

/// 默认空信任表实现：不放行任何“记住”授权。
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopTrustLookup;

impl TrustLookup for NoopTrustLookup {
    fn has_command_prefix(&self, _shell: ShellKind, _prefix: &[String]) -> bool {
        false
    }

    fn allows_external_dir(&self, _canonical_path: &Path, _access: PathAccessKind) -> bool {
        false
    }

    fn allows_tool(&self, _tool_name: &str) -> bool {
        false
    }
}

/// 策略引擎构造期间的初始化错误（主要来自工作区或只读授权目录规范化失败）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    Sandbox(SandboxError),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sandbox(err) => write!(f, "工作区沙箱初始化失败: {err}"),
        }
    }
}

impl std::error::Error for PolicyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sandbox(err) => Some(err),
        }
    }
}

impl From<SandboxError> for PolicyError {
    fn from(value: SandboxError) -> Self {
        Self::Sandbox(value)
    }
}

/// `ApprovalPolicyEngine` 构造配置。
#[derive(Clone)]
pub struct PolicyConfig {
    /// 当前会话绑定的工作区根目录；为 `None` 时表示未绑定工作区，禁止使用相对路径。
    pub workspace_root: Option<PathBuf>,
    /// 本回合生效的审批模式（`read_only` / `auto_edit` / `full_auto`）。
    pub mode: ApprovalMode,
    /// 当前运行绑定的终端 Shell 种类；用于命令词法复检与 `CommandPrefix` 记住选项构造。
    pub shell_kind: Option<ShellKind>,
    /// 全局受保护路径黑名单（由 `policy.json` 的 `protectedPaths` 下发）。
    pub protected_paths: Vec<String>,
    /// 只读授权目录列表（如命令溢写日志目录）；仅对 `PathAccessKind::Read` 放行，严禁放行写入。
    pub read_only_allowed_roots: Vec<PathBuf>,
    /// 第 5 步记住授权只读视图。
    pub trust: Arc<dyn TrustLookup>,
}

impl fmt::Debug for PolicyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PolicyConfig")
            .field("workspace_root", &self.workspace_root)
            .field("mode", &self.mode)
            .field("shell_kind", &self.shell_kind)
            .field("protected_paths", &self.protected_paths)
            .field("read_only_allowed_roots", &self.read_only_allowed_roots)
            .finish()
    }
}

impl PolicyConfig {
    /// 以指定可选工作区根目录构造默认配置（`AutoEdit` 模式、空受保护路径、空信任表）。
    #[must_use]
    pub fn new(workspace_root: Option<impl Into<PathBuf>>) -> Self {
        Self {
            workspace_root: workspace_root.map(Into::into),
            mode: ApprovalMode::AutoEdit,
            shell_kind: None,
            protected_paths: Vec::new(),
            read_only_allowed_roots: Vec::new(),
            trust: Arc::new(NoopTrustLookup),
        }
    }

    #[must_use]
    pub fn with_mode(mut self, mode: ApprovalMode) -> Self {
        self.mode = mode;
        self
    }

    #[must_use]
    pub fn with_shell_kind(mut self, shell_kind: Option<ShellKind>) -> Self {
        self.shell_kind = shell_kind;
        self
    }

    #[must_use]
    pub fn with_protected_paths(mut self, protected_paths: Vec<String>) -> Self {
        self.protected_paths = protected_paths;
        self
    }

    #[must_use]
    pub fn with_read_only_allowed_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.read_only_allowed_roots = roots;
        self
    }

    #[must_use]
    pub fn with_trust(mut self, trust: Arc<dyn TrustLookup>) -> Self {
        self.trust = trust;
        self
    }
}
