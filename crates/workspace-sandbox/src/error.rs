//! 工作区路径沙箱错误类型（零上层策略与微内核依赖）。

use std::fmt;
use std::path::PathBuf;

/// 工作区路径沙箱初始化或根目录校验错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    /// 工作区根目录或额外授权目录不存在、不可规范化、不是目录或落在非法命名空间。
    InvalidWorkspaceRoot { path: PathBuf, reason: String },
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWorkspaceRoot { path, reason } => {
                write!(f, "无效的工作区目录 `{}`: {reason}", path.display())
            }
        }
    }
}

impl std::error::Error for SandboxError {}
