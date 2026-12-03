//! 文件沙箱执行期纵深防御、路径边界复核、TOCTOU 二次核对与公共参数/异步取消辅助。

use std::fs;
use std::io::ErrorKind;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use agent_core::{CancelToken, CoreError, ToolOutput, ToolResultContent};
use approval_policy::{
    PathCheckOutcome, PathViolation, PolicyError, WorkspacePathValidator, is_absolute_path_pattern,
    is_unanchored_glob_pattern, path_glob_match, path_glob_match_unanchored,
    strip_windows_verbatim_drive_prefix,
};
use serde_json::{Map, Value};

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsSandboxConfig {
    pub workspace_root: PathBuf,
    pub extra_allowed_roots: Vec<PathBuf>,
    pub denied_path_patterns: Vec<String>,
    pub outside_workspace: OutsidePolicy,
}

impl FsSandboxConfig {
    /// 以指定工作区根目录创建默认安全配置（`outside_workspace = OutsidePolicy::Deny`）。
    #[must_use]
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            extra_allowed_roots: Vec::new(),
            denied_path_patterns: Vec::new(),
            outside_workspace: OutsidePolicy::Deny,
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
#[derive(Debug, Clone)]
pub(crate) struct FsSandbox {
    validator: WorkspacePathValidator,
    denied_path_patterns: Vec<String>,
    outside_workspace: OutsidePolicy,
}

impl FsSandbox {
    /// 校验并规范化工作区根目录与额外授权目录，初始化共享沙箱上下文。
    pub(crate) fn new(config: FsSandboxConfig) -> Result<Self, PolicyError> {
        let validator =
            WorkspacePathValidator::new(&config.workspace_root, config.extra_allowed_roots)?;
        Ok(Self {
            validator,
            denied_path_patterns: config.denied_path_patterns,
            outside_workspace: config.outside_workspace,
        })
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
        if self.denied_path_patterns.is_empty() {
            return None;
        }
        let ci = cfg!(windows);
        for pat in &self.denied_path_patterns {
            let matched = if inside_workspace {
                if let Some(rel) = relative_path {
                    if is_absolute_path_pattern(pat) {
                        path_glob_match(pat, resolved_str, ci)
                    } else {
                        path_glob_match(pat, rel, ci)
                    }
                } else {
                    matches_outside_pattern(pat, resolved_str, ci)
                }
            } else {
                matches_outside_pattern(pat, resolved_str, ci)
            };
            if matched {
                return Some(pat.clone());
            }
        }
        None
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

    /// 按逐级核验方式创建缺失父目录，防止 `create_dir_all` 在 TOCTOU 窗口穿透已被替换的软链接祖先。
    pub(crate) fn create_missing_parents_safely(
        &self,
        target: &ResolvedTarget,
    ) -> Result<(), String> {
        let Some(parent) = target.path.parent() else {
            return Err(format!("目标路径缺少合法父目录: {}", target.path.display()));
        };
        if parent.as_os_str().is_empty() {
            return Ok(());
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

        for seg in missing_rev.into_iter().rev() {
            probe.push(&seg);
            match fs::create_dir(&probe) {
                Ok(()) => {}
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

        Ok(())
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

fn matches_outside_pattern(pattern: &str, resolved_str: &str, ci: bool) -> bool {
    if is_absolute_path_pattern(pattern) {
        path_glob_match(pattern, resolved_str, ci)
    } else if is_unanchored_glob_pattern(pattern) {
        path_glob_match_unanchored(pattern, resolved_str, ci)
    } else {
        false
    }
}

/// 判断给定路径条目是否为符号链接或 Windows Directory Junction（重解析点重定向）。
///
/// Rust 1.97 在 Windows 上对 `mklink /J` 目录联接（`IO_REPARSE_TAG_MOUNT_POINT`）
/// 已使 `symlink_metadata().file_type().is_symlink()` 返回 `true`、`is_dir()` 返回 `false`；
/// 此处仍额外对带 `FILE_ATTRIBUTE_REPARSE_POINT`（`0x0400`）的条目用 `fs::read_link`
/// 与规范路径偏移检查做纵深兜底，覆盖非符号链接类重解析点重定向，同时避免误伤普通云盘占位目录。
pub(crate) fn is_symlink_or_reparse_link(path: &Path, meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }

    #[cfg(windows)]
    {
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            if fs::read_link(path).is_ok() {
                return true;
            }
            if meta.file_type().is_dir() {
                let Ok(canon) = fs::canonicalize(path) else {
                    return true;
                };
                if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                    if let Ok(canon_parent) = fs::canonicalize(parent) {
                        if !paths_equivalent(&canon, &canon_parent.join(name)) {
                            return true;
                        }
                    } else {
                        return true;
                    }
                }
            }
        }
    }

    let _ = path;
    false
}

/// 剥离 Windows `\\?\` 盘符逐字前缀以获得稳定的展示/校验路径。
pub(crate) fn strip_display_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    PathBuf::from(strip_windows_verbatim_drive_prefix(&raw))
}

/// 比较两个路径在当前平台上是否指向同一逻辑位置（剥离 Windows `\\?\` 并按盘符/分量 ASCII 大小写不敏感比较）。
pub(crate) fn paths_equivalent(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let a_raw = a.to_string_lossy();
        let b_raw = b.to_string_lossy();
        let a_clean = strip_windows_verbatim_drive_prefix(&a_raw).replace('/', "\\");
        let b_clean = strip_windows_verbatim_drive_prefix(&b_raw).replace('/', "\\");
        a_clean.eq_ignore_ascii_case(&b_clean)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// 构造成功的纯文本 `ToolOutput`。
pub(crate) fn ok_text(text: String) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(text)],
        is_error: false,
    }
}

/// 构造可恢复业务错误 `ToolOutput { is_error: true }`。
pub(crate) fn err_text(message: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(message.into())],
        is_error: true,
    }
}

/// 校验工具入参顶层为 JSON 对象。
pub(crate) fn parse_object(args: &Value) -> Result<&Map<String, Value>, String> {
    args.as_object()
        .ok_or_else(|| "工具入参必须是 JSON 对象".to_owned())
}

/// 提取必填字符串参数。
pub(crate) fn required_string<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str, String> {
    let Some(val) = obj.get(key) else {
        return Err(format!("缺少必需参数 `{key}`"));
    };
    val.as_str()
        .ok_or_else(|| format!("参数 `{key}` 必须为字符串"))
}

/// 提取可选正整数参数（`>= 1`，缺省或 `null` 时取 `default`）。
pub(crate) fn optional_positive_usize(
    obj: &Map<String, Value>,
    key: &str,
    default: usize,
) -> Result<usize, String> {
    let Some(val) = obj.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    let Some(n) = val.as_u64() else {
        return Err(format!("参数 `{key}` 必须为大于等于 1 的整数"));
    };
    if n < 1 {
        return Err(format!("参数 `{key}` 必须大于等于 1，实际为 {n}"));
    }
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

/// 提取可选布尔参数（缺省或 `null` 时取 `default`）。
pub(crate) fn optional_bool(
    obj: &Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, String> {
    let Some(val) = obj.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    val.as_bool()
        .ok_or_else(|| format!("参数 `{key}` 必须为布尔值"))
}

/// 在存在 Tokio 运行时时卸载阻塞文件 I/O 至 `spawn_blocking` 并与 `CancelToken` 竞态；
/// 若调用方处于无 Tokio 运行时的同步/自定义执行器环境中则直接协作执行，避免 panic。
pub(crate) async fn run_blocking_cancellable<F>(
    cancel: CancelToken,
    work: F,
) -> Result<ToolOutput, CoreError>
where
    F: FnOnce(CancelToken) -> Result<ToolOutput, CoreError> + Send + 'static,
{
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            let worker_cancel = cancel.clone();
            let mut join = handle.spawn_blocking(move || work(worker_cancel));
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(CoreError::Cancelled),
                res = &mut join => match res {
                    Ok(result) => result,
                    Err(join_err) => Err(CoreError::Internal {
                        message: format!("文件沙箱后台任务异常中止: {join_err}"),
                    }),
                },
            }
        }
        Err(_) => work(cancel),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use agent_core::{CancelSource, CoreError};
    use tokio::sync::Notify;

    use super::{ok_text, run_blocking_cancellable};

    #[tokio::test]
    async fn run_blocking_cancellable_aborts_in_flight_worker_immediately_on_cancel() {
        let cancel_source = CancelSource::new();
        let started = Arc::new(Notify::new());
        let worker_saw_cancel = Arc::new(AtomicBool::new(false));

        let started_worker = Arc::clone(&started);
        let saw_worker = Arc::clone(&worker_saw_cancel);
        let token = cancel_source.token();

        let task = tokio::spawn(async move {
            run_blocking_cancellable(token, move |cancel| {
                started_worker.notify_one();
                for _ in 0..500 {
                    if cancel.is_cancelled() {
                        saw_worker.store(true, Ordering::SeqCst);
                        return Err(CoreError::Cancelled);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(ok_text("finished".to_owned()))
            })
            .await
        });

        started.notified().await;
        cancel_source.cancel();

        let outcome = task.await.expect("任务不应 panic");
        assert_eq!(outcome, Err(CoreError::Cancelled));

        for _ in 0..100 {
            if worker_saw_cancel.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            worker_saw_cancel.load(Ordering::SeqCst),
            "后台阻塞线程也必须感知到 CancelToken 并协作退出"
        );
    }
}
