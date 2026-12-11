//! 文件沙箱执行期纵深防御、路径边界复核、TOCTOU 二次核对与公共参数/异步取消辅助。

use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{CapturedFileChange, CoreError, FileSnapshotPreState, FileSnapshotRecorder};
use workspace_sandbox::{
    PathCheckOutcome, PathViolation, SandboxError, WorkspacePathValidator, find_denied_path_pattern,
};
pub(crate) use workspace_sandbox::{paths_equivalent, snapshot_path_key, strip_display_path};

pub(crate) use crate::helpers::is_symlink_or_reparse_link;

/// 路径越出工作区边界时的工具层处理策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutsidePolicy {
    /// 默认独立拒绝任何工作区外路径（适用于未接入审批门禁的调用方）。
    #[default]
    Deny,
    /// 仅当宿主已装配 `ApprovalPolicyEngine` + `ApprovalHandler` 时启用：
    /// 仍无条件拦截硬拒绝、悬空软链、不存在尾部穿越与不可解析路径，
    /// 仅对通过审批门禁的合法规范化区外路径放行并在 I/O 前二次核对。
    AllowViaApprovalGate,
}

/// 文件沙箱工具集统一配置。
#[derive(Clone)]
pub struct FsSandboxConfig {
    pub workspace_root: PathBuf,
    pub extra_allowed_roots: Vec<PathBuf>,
    /// 仅允许只读访问的额外根目录（如会话命令溢写日志目录）；`write`/`edit` 严禁写入。
    pub read_only_roots: Vec<PathBuf>,
    pub denied_path_patterns: Vec<String>,
    pub outside_workspace: OutsidePolicy,
    /// 可选文件变更前快照记录器（`write` / `edit` 写盘成功后同步上报；ADR-0023 第 2 节）。
    pub snapshot_recorder: Option<Arc<dyn FileSnapshotRecorder>>,
}

impl fmt::Debug for FsSandboxConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FsSandboxConfig")
            .field("workspace_root", &self.workspace_root)
            .field("extra_allowed_roots", &self.extra_allowed_roots)
            .field("read_only_roots", &self.read_only_roots)
            .field("denied_path_patterns", &self.denied_path_patterns)
            .field("outside_workspace", &self.outside_workspace)
            .field("has_snapshot_recorder", &self.snapshot_recorder.is_some())
            .finish()
    }
}

impl PartialEq for FsSandboxConfig {
    fn eq(&self, other: &Self) -> bool {
        let recorders_eq = match (&self.snapshot_recorder, &other.snapshot_recorder) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        self.workspace_root == other.workspace_root
            && self.extra_allowed_roots == other.extra_allowed_roots
            && self.read_only_roots == other.read_only_roots
            && self.denied_path_patterns == other.denied_path_patterns
            && self.outside_workspace == other.outside_workspace
            && recorders_eq
    }
}

impl Eq for FsSandboxConfig {}

impl FsSandboxConfig {
    /// 以指定工作区根目录创建默认安全配置（`outside_workspace = OutsidePolicy::Deny`）。
    #[must_use]
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            extra_allowed_roots: Vec::new(),
            read_only_roots: Vec::new(),
            denied_path_patterns: Vec::new(),
            outside_workspace: OutsidePolicy::Deny,
            snapshot_recorder: None,
        }
    }

    /// 追加单个额外授权根目录。
    #[must_use]
    pub fn with_extra_allowed_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.extra_allowed_roots.push(root.into());
        self
    }

    /// 批量追加额外授权根目录。
    #[must_use]
    pub fn with_extra_allowed_roots(mut self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        self.extra_allowed_roots.extend(roots);
        self
    }

    /// 追加单个只读授权根目录（可供 `read` 读取，禁止 `write`/`edit` 修改）。
    #[must_use]
    pub fn with_read_only_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.read_only_roots.push(root.into());
        self
    }

    /// 批量追加只读授权根目录。
    #[must_use]
    pub fn with_read_only_roots(mut self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        self.read_only_roots.extend(roots);
        self
    }

    /// 追加单条禁用路径通配模式。
    #[must_use]
    pub fn with_denied_path_pattern(mut self, pattern: impl Into<String>) -> Self {
        self.denied_path_patterns.push(pattern.into());
        self
    }

    /// 批量追加禁用路径通配模式。
    #[must_use]
    pub fn with_denied_path_patterns(
        mut self,
        patterns: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.denied_path_patterns
            .extend(patterns.into_iter().map(Into::into));
        self
    }

    /// 配置工作区外路径的纵深防御放行策略。
    #[must_use]
    pub const fn with_outside_workspace(mut self, policy: OutsidePolicy) -> Self {
        self.outside_workspace = policy;
        self
    }

    /// 注入文件变更前快照记录器（仅 `write` / `edit` 写盘成功后同步触发）。
    #[must_use]
    pub fn with_snapshot_recorder(mut self, recorder: Arc<dyn FileSnapshotRecorder>) -> Self {
        self.snapshot_recorder = Some(recorder);
        self
    }
}

/// 经 `FsSandbox::resolve_path` 验证通过后的目标路径快照。
#[derive(Debug, Clone)]
pub(crate) struct ResolvedTarget {
    /// 规范化绝对路径（Windows 盘符路径已剥离 `\\?\` 逐字前缀）。
    pub path: PathBuf,
    /// 若落于工作区或额外授权根目录内，记录 `/` 分隔的相对路径供禁用模式匹配。
    pub relative_path: Option<String>,
    /// 该路径是否位于工作区/额外授权根目录之内。
    pub inside_workspace: bool,
}

/// 内部共享文件沙箱上下文，封装已规范化的 `WorkspacePathValidator` 与策略配置。
#[derive(Clone)]
pub(crate) struct FsSandbox {
    validator: WorkspacePathValidator,
    read_only_validators: Vec<WorkspacePathValidator>,
    workspace_root_display: String,
    denied_path_patterns: Vec<String>,
    outside_workspace: OutsidePolicy,
    snapshot_recorder: Option<Arc<dyn FileSnapshotRecorder>>,
}

impl fmt::Debug for FsSandbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FsSandbox")
            .field("workspace_root", &self.workspace_root_display)
            .field("read_only_roots", &self.read_only_validators.len())
            .field("denied_path_patterns", &self.denied_path_patterns)
            .field("outside_workspace", &self.outside_workspace)
            .field("has_snapshot_recorder", &self.snapshot_recorder.is_some())
            .finish()
    }
}

impl FsSandbox {
    /// 校验并规范化工作区根目录与额外授权目录，初始化共享沙箱上下文。
    pub(crate) fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        let mut read_only_validators = Vec::with_capacity(config.read_only_roots.len());
        for ro in &config.read_only_roots {
            read_only_validators.push(WorkspacePathValidator::new(
                ro,
                std::iter::empty::<PathBuf>(),
            )?);
        }
        let all_extra = config
            .extra_allowed_roots
            .into_iter()
            .chain(config.read_only_roots);
        let validator = WorkspacePathValidator::new(&config.workspace_root, all_extra)?;
        let workspace_root_display = strip_display_path(validator.workspace_root())
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            validator,
            read_only_validators,
            workspace_root_display,
            denied_path_patterns: config.denied_path_patterns,
            outside_workspace: config.outside_workspace,
            snapshot_recorder: config.snapshot_recorder,
        })
    }

    /// 拒绝向只读授权目录（如会话命令溢写日志目录）执行写/改操作。
    pub(crate) fn verify_writable(&self, target: &ResolvedTarget) -> Result<(), String> {
        if self.read_only_validators.is_empty() {
            return Ok(());
        }
        let display_str = strip_display_path(&target.path)
            .to_string_lossy()
            .into_owned();
        if self.read_only_validators.iter().any(|v| {
            matches!(
                v.validate(&display_str),
                PathCheckOutcome::InsideWorkspace { .. }
            )
        }) {
            return Err(format!(
                "目标路径位于只读授权目录中，已拒绝修改: {}",
                target.path.display()
            ));
        }
        Ok(())
    }

    pub(crate) fn has_snapshot_recorder(&self) -> bool {
        self.snapshot_recorder.is_some()
    }

    pub(crate) fn record_snapshot(
        &self,
        target: &ResolvedTarget,
        pre_state: FileSnapshotPreState,
        created_parents: Vec<String>,
    ) -> Result<(), CoreError> {
        let Some(ref recorder) = self.snapshot_recorder else {
            return Ok(());
        };
        let display_path = strip_display_path(&target.path);
        let canonical_path = display_path.to_string_lossy().into_owned();
        let path_key = snapshot_path_key(&display_path);
        recorder.record_file_change(CapturedFileChange {
            workspace_root: self.workspace_root_display.clone(),
            canonical_path,
            relative_path: target.relative_path.clone(),
            inside_workspace: target.inside_workspace,
            path_key,
            pre_state,
            created_parents,
        })
    }

    pub(crate) fn validator(&self) -> &WorkspacePathValidator {
        &self.validator
    }

    /// 按 ADR-0012 第 1 节纵深防御契约校验并解析单个原始路径字符串。
    pub(crate) fn resolve_path(&self, raw_path: &str) -> Result<ResolvedTarget, String> {
        match self.validator.validate(raw_path) {
            PathCheckOutcome::InsideWorkspace {
                resolved_path,
                relative_path,
                ..
            } => {
                let resolved_str = resolved_path.to_string_lossy().into_owned();
                if let Some(pattern) =
                    self.find_denied_pattern(true, Some(&relative_path), &resolved_str)
                {
                    return Err(PathViolation::DeniedByPattern {
                        pattern,
                        resolved: resolved_str,
                    }
                    .reason());
                }
                Ok(ResolvedTarget {
                    path: resolved_path,
                    relative_path: Some(relative_path),
                    inside_workspace: true,
                })
            }
            PathCheckOutcome::Violation(violation) => match violation {
                PathViolation::OutsideWorkspace { resolved } => {
                    if let Some(pattern) = self.find_denied_pattern(false, None, &resolved) {
                        return Err(PathViolation::DeniedByPattern { pattern, resolved }.reason());
                    }
                    match self.outside_workspace {
                        OutsidePolicy::Deny => {
                            Err(PathViolation::OutsideWorkspace { resolved }.reason())
                        }
                        OutsidePolicy::AllowViaApprovalGate => Ok(ResolvedTarget {
                            path: PathBuf::from(resolved),
                            relative_path: None,
                            inside_workspace: false,
                        }),
                    }
                }
                // 硬拒绝、悬空软链、不存在尾部穿越、不可解析均无条件拒绝
                other => Err(other.reason()),
            },
        }
    }

    /// 判断候选路径是否命中 `denied_path_patterns`（与 `approval_policy::engine` 语义完全对齐）。
    pub(crate) fn is_denied_path(
        &self,
        inside_workspace: bool,
        relative_path: Option<&str>,
        resolved_str: &str,
    ) -> bool {
        self.find_denied_pattern(inside_workspace, relative_path, resolved_str)
            .is_some()
    }

    fn find_denied_pattern(
        &self,
        inside_workspace: bool,
        relative_path: Option<&str>,
        resolved_str: &str,
    ) -> Option<String> {
        find_denied_path_pattern(
            &self.denied_path_patterns,
            inside_workspace,
            relative_path,
            resolved_str,
        )
        .map(str::to_owned)
    }

    /// 打开已有文件前的二次核对：验证非软链/非目录，重新 `canonicalize` 并复核边界与禁用模式。
    pub(crate) fn verify_existing_file(
        &self,
        target: &ResolvedTarget,
    ) -> Result<(PathBuf, fs::Metadata), String> {
        let meta = match fs::symlink_metadata(&target.path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Err(format!("文件不存在: {}", target.path.display()));
            }
            Err(err) => {
                return Err(format!(
                    "无法读取文件元数据 `{}`: {err}",
                    target.path.display()
                ));
            }
        };

        if is_symlink_or_reparse_link(&target.path, &meta) {
            return Err(format!(
                "目标路径在打开前变更为符号链接或目录联接，已拒绝: {}",
                target.path.display()
            ));
        }
        if meta.is_dir() {
            return Err(format!(
                "目标路径是目录而非普通文件: {}",
                target.path.display()
            ));
        }

        let canon = fs::canonicalize(&target.path)
            .map_err(|err| format!("无法规范化目标文件 `{}`: {err}", target.path.display()))?;
        self.reverify_canonical_against_target(&canon, target)?;
        Ok((canon, meta))
    }

    /// 打开已有目录前的二次核对：验证非软链/目录联接且确为真实目录，并复核边界与禁用模式。
    pub(crate) fn verify_existing_dir(&self, target: &ResolvedTarget) -> Result<PathBuf, String> {
        let meta = match fs::symlink_metadata(&target.path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Err(format!("目录不存在: {}", target.path.display()));
            }
            Err(err) => {
                return Err(format!(
                    "无法读取目录元数据 `{}`: {err}",
                    target.path.display()
                ));
            }
        };

        if is_symlink_or_reparse_link(&target.path, &meta) {
            return Err(format!(
                "目标目录在打开前变更为符号链接或目录联接，已拒绝: {}",
                target.path.display()
            ));
        }
        if !meta.is_dir() {
            return Err(format!("目标路径不是目录: {}", target.path.display()));
        }

        let canon = fs::canonicalize(&target.path)
            .map_err(|err| format!("无法规范化目标目录 `{}`: {err}", target.path.display()))?;
        self.reverify_canonical_against_target(&canon, target)?;
        Ok(canon)
    }

    /// 写入（新建或覆写）前的二次核对：核实父目录真实规范路径、确认目标非软链/非目录并复核边界。
    pub(crate) fn verify_before_write(&self, target: &ResolvedTarget) -> Result<PathBuf, String> {
        let Some(parent) = target.path.parent() else {
            return Err(format!("目标路径缺少合法父目录: {}", target.path.display()));
        };
        let Some(file_name) = target.path.file_name() else {
            return Err(format!("目标路径缺少文件名: {}", target.path.display()));
        };

        let canon_parent = fs::canonicalize(parent)
            .map_err(|err| format!("无法规范化父目录 `{}`: {err}", parent.display()))?;
        if !canon_parent.is_dir() {
            return Err(format!("父路径不是目录: {}", parent.display()));
        }
        if !paths_equivalent(&canon_parent, parent) {
            return Err(format!(
                "父目录在写入前发生路径漂移，已中止写入: {}",
                target.path.display()
            ));
        }

        let final_path = canon_parent.join(file_name);
        let display_final = strip_display_path(&final_path);
        self.reverify_resolved_path(&display_final, target.inside_workspace)?;

        match fs::symlink_metadata(&final_path) {
            Ok(meta) => {
                if is_symlink_or_reparse_link(&final_path, &meta) {
                    return Err(format!(
                        "目标文件在写入前变更为符号链接或目录联接，已拒绝覆写: {}",
                        display_final.display()
                    ));
                }
                if meta.is_dir() {
                    return Err(format!(
                        "目标路径是目录，无法作为文件写入: {}",
                        display_final.display()
                    ));
                }
                let canon_file = fs::canonicalize(&final_path).map_err(|err| {
                    format!(
                        "写入前无法规范化目标文件 `{}`: {err}",
                        display_final.display()
                    )
                })?;
                self.reverify_canonical_against_target(&canon_file, target)?;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "写入前读取目标元数据失败 `{}`: {err}",
                    display_final.display()
                ));
            }
        }

        Ok(final_path)
    }

    /// 按逐级核验方式创建缺失父目录，防止 `create_dir_all` 在 TOCTOU 窗口穿透已被替换的软链接祖先；
    /// 返回本次实际新建的父目录规范路径列表（由浅到深，并发已存在的目录不计入）。
    pub(crate) fn create_missing_parents_safely(
        &self,
        target: &ResolvedTarget,
    ) -> Result<Vec<String>, String> {
        let Some(parent) = target.path.parent() else {
            return Err(format!("目标路径缺少合法父目录: {}", target.path.display()));
        };
        if parent.as_os_str().is_empty() {
            return Ok(Vec::new());
        }

        let mut missing_rev: Vec<std::ffi::OsString> = Vec::new();
        let mut probe = parent.to_path_buf();
        loop {
            match fs::symlink_metadata(&probe) {
                Ok(meta) => {
                    if is_symlink_or_reparse_link(&probe, &meta) {
                        return Err(format!(
                            "已存在祖先在创建父目录前变更为符号链接或目录联接: {}",
                            probe.display()
                        ));
                    }
                    if !meta.is_dir() {
                        return Err(format!("已存在祖先不是目录: {}", probe.display()));
                    }
                    let canon = fs::canonicalize(&probe).map_err(|err| {
                        format!("无法规范化祖先目录 `{}`: {err}", probe.display())
                    })?;
                    if !paths_equivalent(&canon, &probe) {
                        return Err(format!(
                            "祖先目录在创建父目录前发生路径漂移: {}",
                            probe.display()
                        ));
                    }
                    self.reverify_resolved_path(
                        &strip_display_path(&canon),
                        target.inside_workspace,
                    )?;
                    probe = canon;
                    break;
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    let Some(name) = probe.file_name().map(std::ffi::OsStr::to_os_string) else {
                        return Err(format!(
                            "父目录 `{}` 缺少可验证的已存在祖先",
                            parent.display()
                        ));
                    };
                    missing_rev.push(name);
                    let Some(next) = probe.parent() else {
                        return Err(format!(
                            "父目录 `{}` 缺少可验证的已存在祖先",
                            parent.display()
                        ));
                    };
                    probe = next.to_path_buf();
                }
                Err(err) => {
                    return Err(format!(
                        "检查祖先目录 `{}` 元数据失败: {err}",
                        probe.display()
                    ));
                }
            }
        }

        let mut created_parents = Vec::with_capacity(missing_rev.len());
        for seg in missing_rev.into_iter().rev() {
            probe.push(&seg);
            match fs::create_dir(&probe) {
                Ok(()) => {
                    created_parents.push(strip_display_path(&probe).to_string_lossy().into_owned());
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    let meta = fs::symlink_metadata(&probe).map_err(|e| {
                        format!("核验并发创建的目录 `{}` 失败: {e}", probe.display())
                    })?;
                    if is_symlink_or_reparse_link(&probe, &meta) || !meta.is_dir() {
                        return Err(format!(
                            "目标祖先 `{}` 不是真实目录，已拒绝继续创建",
                            probe.display()
                        ));
                    }
                }
                Err(err) => {
                    return Err(format!(
                        "创建父目录 `{}` 失败: {err}",
                        strip_display_path(&probe).display()
                    ));
                }
            }
        }

        Ok(created_parents)
    }

    fn reverify_canonical_against_target(
        &self,
        canon: &Path,
        target: &ResolvedTarget,
    ) -> Result<(), String> {
        if !paths_equivalent(canon, &target.path) {
            return Err(format!(
                "路径在校验与执行之间发生变更，已拒绝: {}",
                target.path.display()
            ));
        }
        let display = strip_display_path(canon);
        self.reverify_resolved_path(&display, target.inside_workspace)
    }

    fn reverify_resolved_path(
        &self,
        display_path: &Path,
        expect_inside_workspace: bool,
    ) -> Result<(), String> {
        let display_str = display_path.to_string_lossy().into_owned();
        if expect_inside_workspace {
            match self.validator.validate(&display_str) {
                PathCheckOutcome::InsideWorkspace {
                    resolved_path,
                    relative_path,
                    ..
                } => {
                    let resolved_str = resolved_path.to_string_lossy().into_owned();
                    if let Some(pattern) =
                        self.find_denied_pattern(true, Some(&relative_path), &resolved_str)
                    {
                        return Err(PathViolation::DeniedByPattern {
                            pattern,
                            resolved: resolved_str,
                        }
                        .reason());
                    }
                    Ok(())
                }
                PathCheckOutcome::Violation(v) => Err(v.reason()),
            }
        } else {
            if let Some(pattern) = self.find_denied_pattern(false, None, &display_str) {
                return Err(PathViolation::DeniedByPattern {
                    pattern,
                    resolved: display_str,
                }
                .reason());
            }
            if self.outside_workspace == OutsidePolicy::Deny {
                return Err(PathViolation::OutsideWorkspace {
                    resolved: display_str,
                }
                .reason());
            }
            Ok(())
        }
    }
}
