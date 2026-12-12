//! 跨平台逐级安全建目录与符号链接/Windows 目录联接（重解析点）检测原语。
//!
//! 供 `tool-fs`、`tool-terminal` 与 `agent-runtime` 共享：
//! - `is_symlink_or_reparse_link`：统一识别 POSIX 符号链接、Windows 目录符号链接与 `mklink /J` 目录联接，
//!   同时避免误伤普通云盘占位目录；
//! - `ensure_safe_dir_chain_with_anchor`：面向已完成规范化锚定的逻辑路径（如 `tool-fs`），
//!   向上探测最深已存在祖先、严格校验规范路径零漂移并执行调用方锚点复核回调，再逐级 `create_dir`；
//! - `ensure_safe_directory`：面向独立绝对目录路径（如日志目录），从根起逐级核验所有已存在祖先非链接且为真实目录
//!   （兼容 macOS `/var`/`/tmp`/`/etc` 系统根软链与 Windows 8.3 短路径名规范化），再逐级安全创建缺失子目录。

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::path::{RawPathKind, classify_raw_path, paths_equivalent, strip_display_path};

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

/// 逐级安全建目录的执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeDirChainOutcome {
    /// 目标目录的规范化展示路径（Windows 盘符路径已剥离 `\\?\` 逐字前缀）。
    pub canonical_dir: PathBuf,
    /// 本次实际新建的目录展示路径列表（由浅到深；并发已存在的目录不计入）。
    pub created_dirs: Vec<String>,
}

/// 判断给定路径条目是否为符号链接或 Windows Directory Junction（重解析点重定向）。
///
/// Rust 1.97 在 Windows 上对 `mklink /J` 目录联接（`IO_REPARSE_TAG_MOUNT_POINT`）
/// 已使 `symlink_metadata().file_type().is_symlink()` 返回 `true`、`is_dir()` 返回 `false`；
/// 此处仍额外对带 `FILE_ATTRIBUTE_REPARSE_POINT`（`0x0400`）的条目用 `fs::read_link`
/// 与规范路径偏移检查做纵深兜底，覆盖非符号链接类重解析点重定向，同时避免误伤普通云盘占位目录。
#[must_use]
pub fn is_symlink_or_reparse_link(path: &Path, meta: &fs::Metadata) -> bool {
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

/// 面向预规范化绝对目录路径的逐级安全建目录原语（供 `tool-fs` 复用）：
///
/// 1. 向上探测最深已存在祖先（每步使用 `fs::symlink_metadata`）；
/// 2. 拒绝符号链接/Windows 目录联接与非目录，验证 `fs::canonicalize` 与逻辑路径严格等价以阻断上层祖先漂移；
/// 3. 将剥离逐字前缀后的锚点路径交给 `verify_anchor` 复核业务边界与禁用模式；
/// 4. 逐级调用 `fs::create_dir` 创建缺失子目录，并发 `AlreadyExists` 时复核其为真实目录且未发生漂移。
pub fn ensure_safe_dir_chain_with_anchor<F>(
    dir: &Path,
    verify_anchor: F,
) -> Result<SafeDirChainOutcome, String>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    let (root_base, segments) = parse_absolute_dir_path(dir)?;

    let mut existing_len = segments.len();
    let anchor_canon = loop {
        let probe = build_path(&root_base, &segments[..existing_len]);
        match fs::symlink_metadata(&probe) {
            Ok(meta) => {
                if is_symlink_or_reparse_link(&probe, &meta) {
                    return Err(format!(
                        "已存在祖先在创建目录前变更为符号链接或目录联接: {}",
                        strip_display_path(&probe).display()
                    ));
                }
                if !meta.is_dir() {
                    return Err(format!(
                        "已存在祖先不是目录: {}",
                        strip_display_path(&probe).display()
                    ));
                }
                let canon = fs::canonicalize(&probe).map_err(|err| {
                    format!(
                        "无法规范化祖先目录 `{}`: {err}",
                        strip_display_path(&probe).display()
                    )
                })?;
                if !paths_equivalent(&canon, &probe) {
                    return Err(format!(
                        "祖先目录在创建目录前发生路径漂移: {}",
                        strip_display_path(&probe).display()
                    ));
                }
                let anchor_display = strip_display_path(&canon);
                verify_anchor(&anchor_display)?;
                break canon;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                if existing_len == 0 {
                    return Err(format!(
                        "目标目录 `{}` 缺少可验证的已存在祖先",
                        strip_display_path(dir).display()
                    ));
                }
                existing_len -= 1;
            }
            Err(err) => {
                return Err(format!(
                    "检查祖先目录 `{}` 元数据失败: {err}",
                    strip_display_path(&probe).display()
                ));
            }
        }
    };

    let mut cur = anchor_canon;
    let created_dirs = create_missing_segments_safely(&mut cur, &segments[existing_len..])?;
    Ok(SafeDirChainOutcome {
        canonical_dir: strip_display_path(&cur),
        created_dirs,
    })
}

/// 独立绝对目录的安全创建便捷原语（供 `tool-terminal`、`agent-runtime` 日志目录复用）：
///
/// 从文件系统根向下逐级核验所有已存在祖先均非符号链接或 Windows 目录联接且确为目录
/// （仅放行 macOS `/var`/`/tmp`/`/etc` 系统根软链与 Windows 8.3 短路径名在同父目录下的规范化），
/// 随后逐级 `fs::create_dir` 创建缺失子目录并返回剥离 `\\?\` 逐字前缀的规范化目录路径。
pub fn ensure_safe_directory(dir: &Path) -> Result<PathBuf, String> {
    let (root_base, segments) = parse_absolute_dir_path(dir)?;

    let mut cur = fs::canonicalize(&root_base)
        .map_err(|err| format!("无法规范化根目录 `{}`: {err}", root_base.display()))?;
    if !cur.is_dir() {
        return Err(format!(
            "根目录不是有效目录: {}",
            strip_display_path(&cur).display()
        ));
    }

    let mut missing_start: Option<usize> = None;
    for (idx, seg) in segments.iter().enumerate() {
        let candidate = cur.join(seg);
        match fs::symlink_metadata(&candidate) {
            Ok(meta) => {
                if is_symlink_or_reparse_link(&candidate, &meta) {
                    if idx == 0 && is_allowed_platform_root_symlink(&candidate) {
                        cur = fs::canonicalize(&candidate).map_err(|err| {
                            format!("无法规范化系统根目录链接 `{}`: {err}", candidate.display())
                        })?;
                        continue;
                    }
                    return Err(format!(
                        "目标目录或其祖先包含符号链接或目录联接，已拒绝: {}",
                        strip_display_path(&candidate).display()
                    ));
                }
                if !meta.is_dir() {
                    return Err(format!(
                        "目标目录的已存在祖先不是目录: {}",
                        strip_display_path(&candidate).display()
                    ));
                }
                cur = canonicalize_verified_child_dir(&cur, &candidate)?;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                missing_start = Some(idx);
                break;
            }
            Err(err) => {
                return Err(format!(
                    "检查目录祖先 `{}` 元数据失败: {err}",
                    strip_display_path(&candidate).display()
                ));
            }
        }
    }

    if let Some(start) = missing_start {
        let _ = create_missing_segments_safely(&mut cur, &segments[start..])?;
    } else {
        verify_final_real_dir(&mut cur)?;
    }

    Ok(strip_display_path(&cur))
}

fn parse_absolute_dir_path(dir: &Path) -> Result<(PathBuf, Vec<OsString>), String> {
    if dir.as_os_str().is_empty() {
        return Err("目标目录路径为空".to_owned());
    }
    let raw = dir.to_string_lossy();
    match classify_raw_path(&raw) {
        RawPathKind::Invalid(violation) => return Err(violation.reason()),
        RawPathKind::WindowsAbsolute(_) => {
            if !cfg!(windows) {
                return Err(format!("目标目录路径不是当前平台绝对路径: {raw}"));
            }
        }
        RawPathKind::UnixAbsolute(_) => {
            if cfg!(windows) {
                return Err(format!("Windows 下目标目录路径必须包含盘符绝对路径: {raw}"));
            }
        }
        RawPathKind::Relative(_) => {
            return Err(format!("目标目录路径必须为绝对路径，不支持相对路径: {raw}"));
        }
    }

    let mut root_base = PathBuf::new();
    let mut segments = Vec::new();
    let mut seen_normal = false;
    for comp in dir.components() {
        match comp {
            Component::Prefix(p) if !seen_normal => root_base.push(p.as_os_str()),
            Component::RootDir if !seen_normal => root_base.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::Normal(seg) => {
                seen_normal = true;
                segments.push(seg.to_os_string());
            }
            Component::ParentDir => {
                return Err(format!(
                    "目标目录路径包含非法父目录穿越分量 `..`: {}",
                    strip_display_path(dir).display()
                ));
            }
            Component::Prefix(_) | Component::RootDir => {
                return Err(format!(
                    "目标目录路径包含意外根分量: {}",
                    strip_display_path(dir).display()
                ));
            }
        }
    }

    if root_base.as_os_str().is_empty() {
        return Err(format!(
            "目标目录路径缺少有效根目录前缀: {}",
            strip_display_path(dir).display()
        ));
    }
    Ok((root_base, segments))
}

fn build_path(root_base: &Path, segments: &[OsString]) -> PathBuf {
    let mut path = root_base.to_path_buf();
    for seg in segments {
        path.push(seg);
    }
    path
}

fn is_allowed_platform_root_symlink(candidate: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let expected = match candidate.to_str() {
            Some("/var") => "/private/var",
            Some("/tmp") => "/private/tmp",
            Some("/etc") => "/private/etc",
            _ => return false,
        };
        fs::canonicalize(candidate).is_ok_and(|canon| canon == Path::new(expected))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = candidate;
        false
    }
}

fn canonicalize_verified_child_dir(
    parent_canon: &Path,
    candidate: &Path,
) -> Result<PathBuf, String> {
    let step_canon = fs::canonicalize(candidate).map_err(|err| {
        format!(
            "无法规范化目录祖先 `{}`: {err}",
            strip_display_path(candidate).display()
        )
    })?;
    if paths_equivalent(&step_canon, candidate) {
        return Ok(step_canon);
    }

    // 兼容 Windows 8.3 短路径名与 macOS 大小写不敏感卷规范化：
    // 仅当规范化后仍位于同一已验证父目录且二次 `symlink_metadata` 仍确认非链接且为真实目录时放行。
    #[cfg(any(windows, target_os = "macos"))]
    {
        let same_parent = step_canon
            .parent()
            .is_some_and(|parent| paths_equivalent(parent, parent_canon));
        if same_parent {
            let recheck = fs::symlink_metadata(candidate).map_err(|err| {
                format!(
                    "复核目录祖先 `{}` 元数据失败: {err}",
                    strip_display_path(candidate).display()
                )
            })?;
            if !is_symlink_or_reparse_link(candidate, &recheck) && recheck.is_dir() {
                return Ok(step_canon);
            }
        }
    }

    let _ = parent_canon;
    Err(format!(
        "目录祖先 `{}` 在校验期间发生路径漂移，已拒绝",
        strip_display_path(candidate).display()
    ))
}

fn create_missing_segments_safely(
    cur: &mut PathBuf,
    missing: &[OsString],
) -> Result<Vec<String>, String> {
    let mut created_dirs = Vec::with_capacity(missing.len());
    for seg in missing {
        let prev = cur.clone();
        cur.push(seg);
        match fs::create_dir(&cur) {
            Ok(()) => {
                created_dirs.push(strip_display_path(cur).to_string_lossy().into_owned());
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&cur).map_err(|e| {
                    format!(
                        "核验并发创建的目录 `{}` 失败: {e}",
                        strip_display_path(cur).display()
                    )
                })?;
                if is_symlink_or_reparse_link(cur, &meta) || !meta.is_dir() {
                    return Err(format!(
                        "并发创建的目录 `{}` 不是真实目录，已拒绝继续创建",
                        strip_display_path(cur).display()
                    ));
                }
                *cur = canonicalize_verified_child_dir(&prev, cur)?;
            }
            Err(err) => {
                return Err(format!(
                    "创建目录 `{}` 失败: {err}",
                    strip_display_path(cur).display()
                ));
            }
        }
    }
    if !missing.is_empty() {
        verify_final_real_dir(cur)?;
    }
    Ok(created_dirs)
}

fn verify_existing_non_link_dir(dir: &Path, label: &str) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(dir).map_err(|err| {
        format!(
            "核验{label} `{}` 失败: {err}",
            strip_display_path(dir).display()
        )
    })?;
    if is_symlink_or_reparse_link(dir, &meta) || !meta.is_dir() {
        return Err(format!(
            "{label} `{}` 不是真实目录，已拒绝继续创建",
            strip_display_path(dir).display()
        ));
    }
    let canon = fs::canonicalize(dir).map_err(|err| {
        format!(
            "规范化{label} `{}` 失败: {err}",
            strip_display_path(dir).display()
        )
    })?;
    if !paths_equivalent(&canon, dir) {
        return Err(format!(
            "{label} `{}` 发生路径漂移，已拒绝",
            strip_display_path(dir).display()
        ));
    }
    Ok(canon)
}

fn verify_final_real_dir(cur: &mut PathBuf) -> Result<(), String> {
    let final_canon = verify_existing_non_link_dir(cur, "目标目录")?;
    *cur = final_canon;
    Ok(())
}

#[cfg(test)]
mod tests;
