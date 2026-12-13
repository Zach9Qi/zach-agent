//! 文件沙箱执行期纵深防御、路径边界复核、TOCTOU 二次核对与公共参数/异步取消辅助。

mod config;
mod verify;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    CapturedFileChange, CapturedLocalImage, CoreError, FileSnapshotPreState, FileSnapshotRecorder,
    LocalImageSnapshotRecorder,
};
use workspace_sandbox::{
    PathCheckOutcome, PathViolation, SandboxError, WorkspacePathValidator, find_denied_path_pattern,
};

pub use config::{FsSandboxConfig, OutsidePolicy};
pub(crate) use workspace_sandbox::{
    is_symlink_or_reparse_link, paths_equivalent, snapshot_path_key, strip_display_path,
};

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
    local_image_snapshot_recorder: Option<Arc<dyn LocalImageSnapshotRecorder>>,
}

impl fmt::Debug for FsSandbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FsSandbox")
            .field("workspace_root", &self.workspace_root_display)
            .field("read_only_roots", &self.read_only_validators.len())
            .field("denied_path_patterns", &self.denied_path_patterns)
            .field("outside_workspace", &self.outside_workspace)
            .field("has_snapshot_recorder", &self.snapshot_recorder.is_some())
            .field(
                "has_local_image_snapshot_recorder",
                &self.local_image_snapshot_recorder.is_some(),
            )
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
            local_image_snapshot_recorder: config.local_image_snapshot_recorder,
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

    pub(crate) fn record_local_image(&self, snapshot: CapturedLocalImage) {
        if let Some(ref recorder) = self.local_image_snapshot_recorder {
            recorder.record_local_image(snapshot);
        }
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

    pub(super) fn find_denied_pattern(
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
}
