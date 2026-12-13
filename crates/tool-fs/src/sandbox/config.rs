//! 文件沙箱公开配置类型与工作区外路径纵深防御策略。

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{FileSnapshotRecorder, LocalImageSnapshotRecorder};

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
    /// 可选同轮本地图片内存快照记录器（`read` 读图校验通过后同步上报；ADR-0030）。
    pub local_image_snapshot_recorder: Option<Arc<dyn LocalImageSnapshotRecorder>>,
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
            .field(
                "has_local_image_snapshot_recorder",
                &self.local_image_snapshot_recorder.is_some(),
            )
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
        let image_recorders_eq = match (
            &self.local_image_snapshot_recorder,
            &other.local_image_snapshot_recorder,
        ) {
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
            && image_recorders_eq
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
            local_image_snapshot_recorder: None,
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

    /// 注入同轮本地图片内存快照记录器（仅 `read` 读图成功后同步触发）。
    #[must_use]
    pub fn with_local_image_snapshot_recorder(
        mut self,
        recorder: Arc<dyn LocalImageSnapshotRecorder>,
    ) -> Self {
        self.local_image_snapshot_recorder = Some(recorder);
        self
    }
}
