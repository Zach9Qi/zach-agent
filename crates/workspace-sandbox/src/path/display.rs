//! 展示路径剥离、跨平台规范化路径键与路径等价判定原语。

use std::path::{Path, PathBuf};

use super::normalize::is_windows_drive_absolute;
#[cfg(windows)]
use super::normalize::{eq_windows_case_insensitive, fold_windows_case_char};

/// 剥离 Windows 盘符逐字长路径前缀 `\\?\`（保留 `\\?\UNC\` 与设备前缀不剥离以便后续拦截）。
#[must_use]
pub fn strip_windows_verbatim_drive_prefix(raw: &str) -> &str {
    if let Some(rest) = raw.strip_prefix(r"\\?\")
        && is_windows_drive_absolute(rest)
    {
        return rest;
    }
    raw
}

/// 剥离展示路径上的 Windows 盘符逐字长路径前缀 `\\?\`。
#[must_use]
pub fn strip_display_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = strip_windows_verbatim_drive_prefix(&raw);
    PathBuf::from(stripped)
}

/// 构造用于跨轮去重与等价判定的规范化路径键（剥离 Windows `\\?\` 逐字前缀并在 Windows 上大小写折叠）。
#[must_use]
pub fn snapshot_path_key(path: &Path) -> String {
    let display = strip_display_path(path);
    let raw = display.to_string_lossy();
    #[cfg(windows)]
    {
        strip_windows_verbatim_drive_prefix(&raw)
            .replace('/', "\\")
            .chars()
            .map(fold_windows_case_char)
            .collect()
    }
    #[cfg(not(windows))]
    {
        raw.into_owned()
    }
}

/// 比较两个路径在当前平台上是否指向同一逻辑位置（剥离 Windows `\\?\` 并按盘符/分量 Unicode 大小写不敏感比较）。
#[must_use]
pub fn paths_equivalent(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let a_raw = a.to_string_lossy();
        let b_raw = b.to_string_lossy();
        let a_clean = strip_windows_verbatim_drive_prefix(&a_raw).replace('/', "\\");
        let b_clean = strip_windows_verbatim_drive_prefix(&b_raw).replace('/', "\\");
        eq_windows_case_insensitive(&a_clean, &b_clean)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// 比较两个工作区/规范路径在当前平台上是否等价（复用 [`paths_equivalent`]）。
#[must_use]
pub fn workspace_roots_equivalent(a: &Path, b: &Path) -> bool {
    paths_equivalent(a, b)
}
