//! `TerminalConfig`、`OutsidePolicy` 与工作目录纵深防御校验。

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::PathBuf;

use agent_core::CoreError;
use workspace_sandbox::{
    PathCheckOutcome, PathViolation, SandboxError, WorkspacePathValidator,
    apply_denied_path_patterns, find_denied_path_pattern, strip_display_path,
};

use crate::shell::ResolvedShell;

/// 终端工具初始化或配置错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalConfigError {
    /// 工作区根目录或额外授权目录不存在、不可规范化或不是目录。
    InvalidWorkspaceRoot { path: PathBuf, reason: String },
    /// 超时等配置参数无效。
    InvalidConfig { message: String },
}

impl fmt::Display for TerminalConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWorkspaceRoot { path, reason } => {
                write!(f, "无效的工作区目录 `{}`: {reason}", path.display())
            }
            Self::InvalidConfig { message } => write!(f, "终端配置无效: {message}"),
        }
    }
}

impl std::error::Error for TerminalConfigError {}

impl From<SandboxError> for TerminalConfigError {
    fn from(value: SandboxError) -> Self {
        match value {
            SandboxError::InvalidWorkspaceRoot { path, reason } => {
                Self::InvalidWorkspaceRoot { path, reason }
            }
        }
    }
}

impl From<TerminalConfigError> for CoreError {
    fn from(value: TerminalConfigError) -> Self {
        Self::InvalidInput {
            message: value.to_string(),
        }
    }
}

/// 默认单次命令执行超时（30 秒）。
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// 默认允许的最小超时下限（1 秒）。
pub const DEFAULT_MIN_TIMEOUT_MS: u64 = 1_000;
/// 默认允许的最大超时上限（120 秒）。
pub const DEFAULT_MAX_TIMEOUT_MS: u64 = 120_000;

/// 执行期对越出工作区边界 `cwd` 的兜底策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutsidePolicy {
    /// 默认策略：工具执行期无条件拒绝工作区外 `cwd`。
    #[default]
    Deny,
    /// 仅当宿主已装配 `ApprovalPolicyEngine` + `ApprovalHandler` 时使用，
    /// 放行经路径校验合法且未命中 `denied_path_patterns` 的区外规范化目录。
    AllowViaApprovalGate,
}

/// 受控终端工具构造配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalConfig {
    /// 主工作区根目录（初始化 `TerminalTool` 时自动规范化并验证为已存在目录）。
    pub workspace_root: PathBuf,
    /// 本轮执行命令的 shell 快照（由宿主每轮解析一次后显式传入，见 ADR-0022 第 5 节）。
    pub shell: ResolvedShell,
    /// 额外授权目录列表（初始化 `TerminalTool` 时一并规范化）。
    pub extra_allowed_roots: Vec<PathBuf>,
    /// 禁用路径通配模式列表（如 `**/.env`、`secrets/**`）。
    pub denied_path_patterns: Vec<String>,
    /// 工作区外 `cwd` 兜底策略（默认 `OutsidePolicy::Deny`）。
    pub outside_workspace: OutsidePolicy,
    /// 省略 `timeout_ms` 时的默认超时毫秒数（默认 `30_000`）。
    pub default_timeout_ms: u64,
    /// 允许的最小超时毫秒数（默认 `1_000`）。
    pub min_timeout_ms: u64,
    /// 允许的最大超时毫秒数（默认 `120_000`）。
    pub max_timeout_ms: u64,
    /// 是否在执行期启用 `command_guard::CommandAnalyzer` 高危命令基线（默认 `true`）。
    pub enable_high_risk_baseline: bool,
    /// 可选自定义原始继承环境变量源（默认 `None` 使用 `std::env::vars_os()`；
    /// 注入的键值仍经过同一套敏感键过滤与非交互覆盖，便于零 `unsafe` 测试环境隔离）。
    pub base_env: Option<Vec<(OsString, OsString)>>,
}

impl TerminalConfig {
    /// 以工作区根目录与本轮 shell 快照创建默认安全配置（不提供不带 shell 的构造路径）。
    #[must_use]
    pub fn new(workspace_root: impl Into<PathBuf>, shell: ResolvedShell) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            shell,
            extra_allowed_roots: Vec::new(),
            denied_path_patterns: Vec::new(),
            outside_workspace: OutsidePolicy::Deny,
            default_timeout_ms: DEFAULT_TIMEOUT_MS,
            min_timeout_ms: DEFAULT_MIN_TIMEOUT_MS,
            max_timeout_ms: DEFAULT_MAX_TIMEOUT_MS,
            enable_high_risk_baseline: true,
            base_env: None,
        }
    }

    /// 追加单个额外授权目录。
    #[must_use]
    pub fn with_extra_allowed_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.extra_allowed_roots.push(root.into());
        self
    }

    /// 追加多个额外授权目录。
    #[must_use]
    pub fn with_extra_allowed_roots(mut self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        self.extra_allowed_roots.extend(roots);
        self
    }

    /// 追加单条禁用路径模式。
    #[must_use]
    pub fn with_denied_path_pattern(mut self, pattern: impl Into<String>) -> Self {
        self.denied_path_patterns.push(pattern.into());
        self
    }

    /// 追加多条禁用路径模式。
    #[must_use]
    pub fn with_denied_path_patterns(mut self, patterns: impl IntoIterator<Item = String>) -> Self {
        self.denied_path_patterns.extend(patterns);
        self
    }

    /// 配置工作区外 `cwd` 兜底策略。
    #[must_use]
    pub const fn with_outside_workspace(mut self, policy: OutsidePolicy) -> Self {
        self.outside_workspace = policy;
        self
    }

    /// 配置超时钳位区间 `[min_ms, max_ms]` 与默认超时 `default_ms`。
    #[must_use]
    pub const fn with_timeout_bounds(mut self, min_ms: u64, default_ms: u64, max_ms: u64) -> Self {
        self.min_timeout_ms = min_ms;
        self.default_timeout_ms = default_ms;
        self.max_timeout_ms = max_ms;
        self
    }

    /// 配置默认超时毫秒数。
    #[must_use]
    pub const fn with_default_timeout_ms(mut self, default_ms: u64) -> Self {
        self.default_timeout_ms = default_ms;
        self
    }

    /// 配置最小超时毫秒数。
    #[must_use]
    pub const fn with_min_timeout_ms(mut self, min_ms: u64) -> Self {
        self.min_timeout_ms = min_ms;
        self
    }

    /// 配置最大超时毫秒数。
    #[must_use]
    pub const fn with_max_timeout_ms(mut self, max_ms: u64) -> Self {
        self.max_timeout_ms = max_ms;
        self
    }

    /// 配置是否启用内置高危命令基线。
    #[must_use]
    pub const fn with_high_risk_baseline(mut self, enabled: bool) -> Self {
        self.enable_high_risk_baseline = enabled;
        self
    }

    /// 覆盖原始继承环境变量源（仍然会经过敏感键过滤与非交互变量注入）。
    #[must_use]
    pub fn with_base_env(mut self, env: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        self.base_env = Some(env.into_iter().collect());
        self
    }

    /// 校验超时区间配置合法性。
    pub(crate) fn validate_timeouts(&self) -> Result<(), TerminalConfigError> {
        if self.min_timeout_ms == 0 {
            return Err(TerminalConfigError::InvalidConfig {
                message: "min_timeout_ms 必须大于 0".to_owned(),
            });
        }
        if self.min_timeout_ms > self.max_timeout_ms {
            return Err(TerminalConfigError::InvalidConfig {
                message: format!(
                    "min_timeout_ms ({}) 不能大于 max_timeout_ms ({})",
                    self.min_timeout_ms, self.max_timeout_ms
                ),
            });
        }
        if self.default_timeout_ms < self.min_timeout_ms
            || self.default_timeout_ms > self.max_timeout_ms
        {
            return Err(TerminalConfigError::InvalidConfig {
                message: format!(
                    "default_timeout_ms ({}) 必须位于 [{}, {}] 区间内",
                    self.default_timeout_ms, self.min_timeout_ms, self.max_timeout_ms
                ),
            });
        }
        Ok(())
    }

    /// 将原始有符号超时入参钳位到 `[min_timeout_ms, max_timeout_ms]`。
    #[must_use]
    pub(crate) fn clamp_timeout_ms(&self, requested: Option<i64>) -> u64 {
        match requested {
            None => self
                .default_timeout_ms
                .clamp(self.min_timeout_ms, self.max_timeout_ms),
            Some(val) if val <= 0 => self.min_timeout_ms,
            Some(val) => u64::try_from(val)
                .unwrap_or(self.max_timeout_ms)
                .clamp(self.min_timeout_ms, self.max_timeout_ms),
        }
    }

    /// 将无符号超时入参钳位到 `[min_timeout_ms, max_timeout_ms]`。
    #[must_use]
    pub(crate) fn clamp_timeout_u64(&self, requested: u64) -> u64 {
        requested.clamp(self.min_timeout_ms, self.max_timeout_ms)
    }
}

/// 经沙箱与禁用模式校验后的执行期工作目录结果。
pub(crate) struct ValidatedCwd {
    pub(crate) path: PathBuf,
    pub(crate) outside_workspace: bool,
}

fn check_outcome_against_policy_detailed(
    outcome: PathCheckOutcome,
    config: &TerminalConfig,
) -> Result<(PathBuf, bool), String> {
    match apply_denied_path_patterns(outcome, &config.denied_path_patterns) {
        PathCheckOutcome::InsideWorkspace { resolved_path, .. } => Ok((resolved_path, false)),
        PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { resolved }) => {
            match config.outside_workspace {
                OutsidePolicy::Deny => Err(PathViolation::OutsideWorkspace { resolved }.reason()),
                OutsidePolicy::AllowViaApprovalGate => Ok((PathBuf::from(resolved), true)),
            }
        }
        PathCheckOutcome::Violation(other) => Err(other.reason()),
    }
}

/// 校验并解析执行期 `cwd`，返回规范目录路径及是否位于工作区外。
pub(crate) fn resolve_and_validate_cwd_detailed(
    validator: &WorkspacePathValidator,
    config: &TerminalConfig,
    raw_cwd: Option<&str>,
) -> Result<ValidatedCwd, String> {
    let candidate = match raw_cwd {
        Some(raw) => check_outcome_against_policy_detailed(validator.validate(raw), config)?.0,
        None => {
            let root = validator.workspace_root().to_path_buf();
            let root_str = root.to_string_lossy().into_owned();
            if let Some(pattern) =
                find_denied_path_pattern(&config.denied_path_patterns, true, Some(""), &root_str)
            {
                return Err(PathViolation::DeniedByPattern {
                    pattern: pattern.to_owned(),
                    resolved: root_str,
                }
                .reason());
            }
            root
        }
    };

    // 拉起子进程前二次核对元数据与规范化真实路径，缩小 TOCTOU 替换窗口。
    fs::symlink_metadata(&candidate)
        .map_err(|err| format!("工作目录 `{}` 不存在或不可访问: {err}", candidate.display()))?;
    let canonical = fs::canonicalize(&candidate)
        .map_err(|err| format!("无法规范化工作目录 `{}`: {err}", candidate.display()))?;
    if !canonical.is_dir() {
        return Err(format!(
            "工作目录 `{}` 不是有效目录",
            strip_display_path(&canonical).display()
        ));
    }

    // 子进程当前目录统一使用常规盘符路径：剥离 `\\?\` 逐字前缀（部分程序不接受该前缀作为当前目录）并复核边界。
    let display_canon = strip_display_path(&canonical);
    let display_str = display_canon.to_string_lossy();
    let (rechecked, outside_workspace) =
        check_outcome_against_policy_detailed(validator.validate(&display_str), config)?;
    Ok(ValidatedCwd {
        path: strip_display_path(&rechecked),
        outside_workspace,
    })
}

/// 校验并解析执行期 `cwd`，返回剥离 Windows 逐字长路径前缀的已存在规范目录路径。
pub(crate) fn resolve_and_validate_cwd(
    validator: &WorkspacePathValidator,
    config: &TerminalConfig,
    raw_cwd: Option<&str>,
) -> Result<PathBuf, String> {
    resolve_and_validate_cwd_detailed(validator, config, raw_cwd).map(|v| v.path)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;
    use workspace_sandbox::WorkspacePathValidator;

    use super::{
        DEFAULT_MAX_TIMEOUT_MS, DEFAULT_MIN_TIMEOUT_MS, DEFAULT_TIMEOUT_MS, OutsidePolicy,
        TerminalConfig, resolve_and_validate_cwd,
    };
    use crate::shell::test_shell;

    #[test]
    fn timeout_clamping_respects_default_and_custom_bounds() {
        let cfg = TerminalConfig::new(".", test_shell());
        assert_eq!(cfg.default_timeout_ms, DEFAULT_TIMEOUT_MS);
        assert_eq!(cfg.min_timeout_ms, DEFAULT_MIN_TIMEOUT_MS);
        assert_eq!(cfg.max_timeout_ms, DEFAULT_MAX_TIMEOUT_MS);
        assert_eq!(cfg.clamp_timeout_ms(None), 30_000);
        assert_eq!(cfg.clamp_timeout_ms(Some(-500)), 1_000);
        assert_eq!(cfg.clamp_timeout_ms(Some(0)), 1_000);
        assert_eq!(cfg.clamp_timeout_ms(Some(500)), 1_000);
        assert_eq!(cfg.clamp_timeout_ms(Some(15_000)), 15_000);
        assert_eq!(cfg.clamp_timeout_ms(Some(500_000)), 120_000);

        let custom = TerminalConfig::new(".", test_shell()).with_timeout_bounds(100, 250, 800);
        assert_eq!(custom.clamp_timeout_ms(None), 250);
        assert_eq!(custom.clamp_timeout_ms(Some(50)), 100);
        assert_eq!(custom.clamp_timeout_ms(Some(5_000)), 800);
    }

    #[test]
    fn invalid_timeout_bounds_are_rejected() {
        assert!(
            TerminalConfig::new(".", test_shell())
                .with_timeout_bounds(0, 100, 200)
                .validate_timeouts()
                .is_err()
        );
        assert!(
            TerminalConfig::new(".", test_shell())
                .with_timeout_bounds(500, 300, 200)
                .validate_timeouts()
                .is_err()
        );
        assert!(
            TerminalConfig::new(".", test_shell())
                .with_timeout_bounds(100, 50, 500)
                .validate_timeouts()
                .is_err()
        );
        assert!(
            TerminalConfig::new(".", test_shell())
                .with_timeout_bounds(100, 600, 500)
                .validate_timeouts()
                .is_err()
        );
    }

    #[test]
    fn cwd_validation_blocks_illegal_denied_and_outside_paths() {
        let base = TempDir::new().expect("创建临时根失败");
        let workspace = base.path().join("ws");
        let sub = workspace.join("sub");
        let secrets = workspace.join("secrets");
        let outside = base.path().join("outside");
        let outside_secrets = outside.join("secrets");
        let outside_env_dir = outside.join(".env.prod");
        fs::create_dir_all(&sub).expect("创建 sub 目录失败");
        fs::create_dir_all(&secrets).expect("创建 secrets 目录失败");
        fs::create_dir_all(&outside_secrets).expect("创建 outside/secrets 目录失败");
        fs::create_dir_all(&outside_env_dir).expect("创建 outside/.env.prod 目录失败");
        fs::write(workspace.join("plain.txt"), "hi").expect("写入样例文件失败");

        let validator = WorkspacePathValidator::new(&workspace, Vec::new()).expect("初始化校验器");
        let cfg = TerminalConfig::new(&workspace, test_shell())
            .with_denied_path_pattern("secrets/**")
            .with_denied_path_pattern("**/secrets/**")
            .with_denied_path_pattern("**/.env")
            .with_denied_path_pattern("**/.env.*");

        // 省略 cwd 落到规范化 workspace_root
        let default_dir = resolve_and_validate_cwd(&validator, &cfg, None).expect("默认目录合法");
        assert_eq!(default_dir, validator.workspace_root());

        // 合法工作区子目录
        let sub_dir = resolve_and_validate_cwd(&validator, &cfg, Some("sub")).expect("子目录合法");
        assert!(sub_dir.ends_with("sub"));

        // 普通文件不能作为 cwd
        assert!(resolve_and_validate_cwd(&validator, &cfg, Some("plain.txt")).is_err());

        // 禁用模式、UNC、空串、NUL、不存在目录、越界目录在 Deny 下均拒绝
        for bad in [
            "",
            "sub\0evil",
            r"\\server\share",
            "secrets",
            "secrets/",
            "../outside",
            "missing_dir",
        ] {
            assert!(
                resolve_and_validate_cwd(&validator, &cfg, Some(bad)).is_err(),
                "非法或越界 cwd `{bad}` 必须被拒绝"
            );
        }

        // AllowViaApprovalGate 下允许合法存在的区外目录，但硬拒绝与区内外禁用模式仍无条件拦截
        let cfg_allow_outside = cfg.with_outside_workspace(OutsidePolicy::AllowViaApprovalGate);
        let outside_resolved =
            resolve_and_validate_cwd(&validator, &cfg_allow_outside, Some("../outside"))
                .expect("AllowViaApprovalGate 应放行合法区外目录");
        assert!(outside_resolved.is_dir());
        for blocked_even_when_allowed in [
            r"\\server\share",
            "secrets",
            "../outside/secrets",
            "../outside/secrets/",
            "../outside/.env.prod",
            "../outside/nonexistent",
        ] {
            assert!(
                resolve_and_validate_cwd(
                    &validator,
                    &cfg_allow_outside,
                    Some(blocked_even_when_allowed)
                )
                .is_err(),
                "AllowViaApprovalGate 下禁用或非法路径 `{blocked_even_when_allowed}` 仍必须拒绝"
            );
        }
    }

    #[test]
    fn omitted_cwd_denies_when_workspace_root_matches_denied_pattern() {
        let base = TempDir::new().expect("创建临时根失败");
        let denied_root = base.path().join("secrets");
        fs::create_dir_all(&denied_root).expect("创建 secrets 目录失败");
        let validator = WorkspacePathValidator::new(&denied_root, Vec::new()).expect("初始化失败");
        let root_pattern = validator.workspace_root().to_string_lossy().into_owned();
        let cfg =
            TerminalConfig::new(&denied_root, test_shell()).with_denied_path_pattern(&root_pattern);

        let err = resolve_and_validate_cwd(&validator, &cfg, None)
            .expect_err("缺省 cwd 命中 workspace_root 禁用模式必须被拒绝");
        assert!(
            err.contains("禁用路径模式"),
            "错误信息应说明命中禁用模式，实际：{err}"
        );
    }
}
