//! 跨平台工作区路径边界校验器。
//!
//! 覆盖 [ADR-0009](../../docs/architecture/adr/0009-approval-policy-and-workspace-boundary.md) 第 3 节：
//! - 相对路径基于规范化 `workspace_root` 解析，禁止依赖进程 CWD；
//! - 已存在目标经 `fs::canonicalize` 展开全部符号链接与 `..`；
//! - 悬空符号链接（`symlink_metadata` 存在但 `canonicalize` 失败）拦截且绝不放行；
//! - 不存在目标通过逐组件规范推进 / 最深已存在祖先规范化 + 尾部非存在片段禁止 `..`/根/盘符校验，
//!   封堵经由越界软链接创建新文件的逃逸路径；
//! - 跨平台拒绝空串、`\0`、Windows 驱动器相对路径（`C:foo` / `\foo`）、UNC（`\\server\share` / `\\?\UNC\...`）
//!   与设备路径（`\\.\...` / `\??\...`），统一剥离盘符逐字长路径前缀 `\\?\` 并按盘符与分量 ASCII 大小写不敏感比较。

mod display;
mod normalize;
mod validator;

#[cfg(test)]
mod tests;

pub use display::{
    paths_equivalent, snapshot_path_key, strip_display_path, strip_windows_verbatim_drive_prefix,
    workspace_roots_equivalent,
};
pub(crate) use normalize::{RawPathKind, classify_raw_path, fold_windows_case_char};
pub use normalize::{canonicalize_workspace_root, validate_windows_path_lexical};
pub use validator::{
    WorkspacePathValidator, extract_external_directory_target, is_forbidden_remember_directory,
    is_path_within_directory, validate_path_without_workspace,
};

/// 原始路径或边界校验的违规原因分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathViolation {
    /// 缺失必需路径参数或参数类型不是字符串。
    MissingOrInvalidType { detail: String },
    /// 路径为空字符串或纯空白字符串。
    EmptyPath,
    /// 路径包含 NUL (`\0`) 字节。
    NullByte,
    /// 路径包含非法控制字符（如 `\n`、`\r`、`\x1b` 等）。
    ControlChar,
    /// Windows 驱动器相对路径（如 `C:foo`、`C:`）或当前盘符根相对路径（如 `\Windows`）。
    DriveRelativePath { raw: String },
    /// UNC 网络路径（如 `\\server\share\x`、`\\?\UNC\server\share\x`）。
    UncPath { raw: String },
    /// 设备或内核命名空间路径（如 `\\.\PhysicalDrive0`、`\??\...`、非盘符 `\\?\...`）。
    DevicePath { raw: String },
    /// 路径分量包含平台非法语法或等价别名混淆（如 Windows NTFS 备用数据流 `:`、尾随 `.` 或空格）。
    InvalidPathSegment { raw: String, detail: String },
    /// 目标或祖先表现为悬空符号链接，无法安全解析真实位置。
    DanglingSymlink { raw: String },
    /// 目标不存在且未存在尾部包含 `..` 或非法前缀，存在穿越风险。
    TraversalInNonExistentTail { raw: String },
    /// 路径越出已授权工作区目录范围。
    OutsideWorkspace { resolved: String },
    /// 文件系统元数据不可读或无法安全解析。
    Unresolvable { raw: String, detail: String },
    /// 未绑定工作区时拒绝依赖相对路径。
    RelativeWithoutWorkspace { raw: String },
    /// 命中明确配置的禁用路径模式。
    DeniedByPattern { pattern: String, resolved: String },
}

impl PathViolation {
    /// 该路径违规是否属于必须直接 `Deny` 的非法/禁用类别。
    #[must_use]
    pub const fn is_hard_deny(&self) -> bool {
        matches!(
            self,
            Self::MissingOrInvalidType { .. }
                | Self::EmptyPath
                | Self::NullByte
                | Self::ControlChar
                | Self::DriveRelativePath { .. }
                | Self::UncPath { .. }
                | Self::DevicePath { .. }
                | Self::InvalidPathSegment { .. }
                | Self::RelativeWithoutWorkspace { .. }
                | Self::DeniedByPattern { .. }
        )
    }

    /// 生成面向用户与模型的中文说明文案。
    #[must_use]
    pub fn reason(&self) -> String {
        match self {
            Self::MissingOrInvalidType { detail } => format!("路径参数缺失或类型无效: {detail}"),
            Self::EmptyPath => "路径参数为空字符串".to_owned(),
            Self::NullByte => "路径参数包含非法空字符 (\\0)".to_owned(),
            Self::ControlChar => "路径参数包含非法控制字符".to_owned(),
            Self::DriveRelativePath { raw } => {
                format!("拒绝驱动器相对路径 `{raw}`（禁止依赖进程盘符当前目录）")
            }
            Self::UncPath { raw } => format!("拦截 UNC 网络路径 `{raw}`"),
            Self::DevicePath { raw } => format!("拒绝设备命名空间路径 `{raw}`"),
            Self::InvalidPathSegment { raw, detail } => {
                format!("拒绝包含非法分量的路径 `{raw}`: {detail}")
            }
            Self::DanglingSymlink { raw } => format!("路径 `{raw}` 涉及悬空符号链接，拒绝自动放行"),
            Self::TraversalInNonExistentTail { raw } => {
                format!("不存在目标路径 `{raw}` 包含非法父目录穿越分量")
            }
            Self::OutsideWorkspace { resolved } => {
                format!("目标路径 `{resolved}` 越出工作区边界")
            }
            Self::Unresolvable { raw, detail } => {
                format!("路径 `{raw}` 无法安全解析: {detail}")
            }
            Self::RelativeWithoutWorkspace { raw } => {
                format!("未绑定工作区，禁止解析相对路径 `{raw}`")
            }
            Self::DeniedByPattern { pattern, resolved } => {
                format!("路径 `{resolved}` 命中禁用路径模式 `{pattern}`")
            }
        }
    }
}

/// 工作区路径校验的最终结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathCheckOutcome {
    /// 路径位于工作区或额外授权根目录内。
    InsideWorkspace {
        /// 规范化后的绝对路径（Windows 盘符路径已去除 `\\?\` 逐字前缀）。
        resolved_path: std::path::PathBuf,
        /// 相对于匹配根目录的规范化相对路径（统一以 `/` 分隔，用于 `path_pattern` 匹配）。
        relative_path: String,
        /// 目标在校验时刻是否已真实存在。
        exists: bool,
    },
    /// 路径存在越界、软链接逃逸或非法格式违规。
    Violation(PathViolation),
}

/// 跨平台纯词法 Windows 路径边界校验结果（便于在任意宿主平台执行 Windows 专项测试与复核）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsLexicalOutcome {
    InsideWorkspace {
        normalized_path: String,
        relative_path: String,
    },
    Violation(PathViolation),
}
