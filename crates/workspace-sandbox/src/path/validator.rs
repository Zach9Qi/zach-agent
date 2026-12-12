//! 工作区边界校验器：规范化根目录、逐组件符号链接展开与不存在尾部祖先回溯。

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::denied::find_denied_path_pattern;
use crate::error::SandboxError;

use super::display::{paths_equivalent, strip_display_path};
use super::normalize::{NormalizedPathKey, RawPathKind, classify_raw_path};
use super::{PathCheckOutcome, PathViolation};

/// 规范化后的允许根目录（用于精确按路径分量执行边界前缀比较）。
#[derive(Debug, Clone)]
struct CanonicalRoot {
    /// 供 `fs::canonicalize` / `join` 使用的真实规范路径。
    canonical: PathBuf,
    /// 展示用路径（Windows 上已剥离 `\\?\` 逐字前缀）。
    display: PathBuf,
    /// 按平台提取的可比较前缀表示。
    match_key: NormalizedPathKey,
}

fn build_canonical_root(path: &Path) -> Result<CanonicalRoot, SandboxError> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(SandboxError::InvalidWorkspaceRoot {
            path: path.to_path_buf(),
            reason: "工作区路径为空、包含空字符或控制字符".to_owned(),
        });
    }
    let canonical = fs::canonicalize(path).map_err(|err| SandboxError::InvalidWorkspaceRoot {
        path: path.to_path_buf(),
        reason: format!("无法规范化目录: {err}"),
    })?;
    if !canonical.is_dir() {
        return Err(SandboxError::InvalidWorkspaceRoot {
            path: path.to_path_buf(),
            reason: "目标路径不是目录".to_owned(),
        });
    }
    let display = strip_display_path(&canonical);
    let match_key = NormalizedPathKey::from_canonical_path(&canonical).map_err(|reason| {
        SandboxError::InvalidWorkspaceRoot {
            path: path.to_path_buf(),
            reason,
        }
    })?;
    Ok(CanonicalRoot {
        canonical,
        display,
        match_key,
    })
}

struct ResolvedTargetPath {
    ancestor_key: NormalizedPathKey,
    tail: Vec<OsString>,
    resolved_display: PathBuf,
    exists: bool,
}

fn finalize_resolved_target(
    canonical_ancestor: PathBuf,
    tail: Vec<OsString>,
    exists: bool,
    raw_path: &str,
) -> Result<ResolvedTargetPath, PathViolation> {
    let ancestor_key =
        NormalizedPathKey::from_canonical_path(&canonical_ancestor).map_err(|detail| {
            PathViolation::Unresolvable {
                raw: raw_path.to_owned(),
                detail,
            }
        })?;
    let mut resolved_display = strip_display_path(&canonical_ancestor);
    for seg in &tail {
        resolved_display.push(seg);
    }
    Ok(ResolvedTargetPath {
        ancestor_key,
        tail,
        resolved_display,
        exists,
    })
}

fn resolve_absolute_target(
    raw_path: &str,
    target: &Path,
) -> Result<ResolvedTargetPath, PathViolation> {
    match fs::symlink_metadata(target) {
        Ok(_) => match fs::canonicalize(target) {
            Ok(canon) => finalize_resolved_target(canon, Vec::new(), true, raw_path),
            Err(_) => Err(PathViolation::DanglingSymlink {
                raw: raw_path.to_owned(),
            }),
        },
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let has_parent_dir = target
                .components()
                .any(|c| matches!(c, Component::ParentDir));
            if has_parent_dir {
                resolve_absolute_with_parent_dirs(raw_path, target)
            } else {
                resolve_nonexistent_by_ancestor_walk(raw_path, target)
            }
        }
        Err(err) => Err(PathViolation::Unresolvable {
            raw: raw_path.to_owned(),
            detail: err.to_string(),
        }),
    }
}

fn resolve_nonexistent_by_ancestor_walk(
    raw_path: &str,
    target: &Path,
) -> Result<ResolvedTargetPath, PathViolation> {
    let mut components: Vec<Component<'_>> = target.components().collect();
    let mut tail_rev: Vec<OsString> = Vec::new();

    while let Some(last) = components.pop() {
        match last {
            Component::Normal(seg) => tail_rev.push(seg.to_os_string()),
            Component::CurDir => continue,
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(PathViolation::TraversalInNonExistentTail {
                    raw: raw_path.to_owned(),
                });
            }
        }

        let ancestor: PathBuf = components.iter().collect();
        if ancestor.as_os_str().is_empty() {
            break;
        }
        match fs::symlink_metadata(&ancestor) {
            Ok(_) => match fs::canonicalize(&ancestor) {
                Ok(canon_ancestor) => {
                    if !canon_ancestor.is_dir() {
                        return Err(PathViolation::Unresolvable {
                            raw: raw_path.to_owned(),
                            detail: format!(
                                "最深已存在祖先 `{}` 不是目录",
                                strip_display_path(&canon_ancestor).display()
                            ),
                        });
                    }
                    tail_rev.reverse();
                    return finalize_resolved_target(canon_ancestor, tail_rev, false, raw_path);
                }
                Err(_) => {
                    return Err(PathViolation::DanglingSymlink {
                        raw: raw_path.to_owned(),
                    });
                }
            },
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(PathViolation::Unresolvable {
                    raw: raw_path.to_owned(),
                    detail: err.to_string(),
                });
            }
        }
    }

    Err(PathViolation::OutsideWorkspace {
        resolved: raw_path.to_owned(),
    })
}

fn resolve_absolute_with_parent_dirs(
    raw_path: &str,
    target: &Path,
) -> Result<ResolvedTargetPath, PathViolation> {
    let mut root_base = PathBuf::new();
    let mut remaining = PathBuf::new();
    let mut in_prefix = true;

    for comp in target.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir if in_prefix => {
                root_base.push(comp.as_os_str());
            }
            other => {
                in_prefix = false;
                remaining.push(other.as_os_str());
            }
        }
    }

    let canon_root = fs::canonicalize(&root_base).map_err(|err| PathViolation::Unresolvable {
        raw: raw_path.to_owned(),
        detail: format!("无法规范化根路径 `{}`: {err}", root_base.display()),
    })?;

    resolve_from_base(raw_path, canon_root, &remaining)
}

fn resolve_from_base(
    raw_path: &str,
    mut cur: PathBuf,
    rel_path: &Path,
) -> Result<ResolvedTargetPath, PathViolation> {
    let mut tail: Vec<OsString> = Vec::new();
    let mut entered_nonexistent = false;

    for comp in rel_path.components() {
        match comp {
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir => {
                return Err(PathViolation::TraversalInNonExistentTail {
                    raw: raw_path.to_owned(),
                });
            }
            Component::ParentDir => {
                if entered_nonexistent {
                    return Err(PathViolation::TraversalInNonExistentTail {
                        raw: raw_path.to_owned(),
                    });
                }
                if let Some(parent) = cur.parent() {
                    cur = fs::canonicalize(parent).map_err(|err| PathViolation::Unresolvable {
                        raw: raw_path.to_owned(),
                        detail: err.to_string(),
                    })?;
                }
            }
            Component::Normal(seg) => {
                if entered_nonexistent {
                    tail.push(seg.to_os_string());
                    continue;
                }
                let next = cur.join(seg);
                match fs::symlink_metadata(&next) {
                    Ok(_) => match fs::canonicalize(&next) {
                        Ok(canon) => cur = canon,
                        Err(_) => {
                            return Err(PathViolation::DanglingSymlink {
                                raw: raw_path.to_owned(),
                            });
                        }
                    },
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        if !cur.is_dir() {
                            return Err(PathViolation::Unresolvable {
                                raw: raw_path.to_owned(),
                                detail: format!(
                                    "已存在祖先 `{}` 不是目录",
                                    strip_display_path(&cur).display()
                                ),
                            });
                        }
                        entered_nonexistent = true;
                        tail.push(seg.to_os_string());
                    }
                    Err(err) => {
                        return Err(PathViolation::Unresolvable {
                            raw: raw_path.to_owned(),
                            detail: err.to_string(),
                        });
                    }
                }
            }
        }
    }

    finalize_resolved_target(cur, tail, !entered_nonexistent, raw_path)
}

/// 在无工作区上下文中校验路径安全性：相对路径直接拒决，绝对路径仍执行非法语法、软链与穿越检查。
pub fn validate_path_without_workspace(raw_path: &str) -> Result<PathBuf, PathViolation> {
    let resolved = match classify_raw_path(raw_path) {
        RawPathKind::Invalid(violation) => return Err(violation),
        RawPathKind::Relative(_) => {
            return Err(PathViolation::RelativeWithoutWorkspace {
                raw: raw_path.to_owned(),
            });
        }
        RawPathKind::WindowsAbsolute(abs) => {
            if cfg!(windows) {
                resolve_absolute_target(raw_path, Path::new(abs))?
            } else {
                return Err(PathViolation::OutsideWorkspace {
                    resolved: abs.to_owned(),
                });
            }
        }
        RawPathKind::UnixAbsolute(abs) => {
            if cfg!(windows) {
                return Err(PathViolation::DriveRelativePath {
                    raw: raw_path.to_owned(),
                });
            }
            resolve_absolute_target(raw_path, Path::new(abs))?
        }
    };
    Ok(resolved.resolved_display)
}

/// 判断已解析目标路径是否落在指定目录（要求目录真实存在且按规范祖先判定，兼容尚未创建尾部）。
#[must_use]
pub fn is_path_within_directory(target: &Path, dir: &Path) -> bool {
    let Ok(canon_dir) = fs::canonicalize(dir) else {
        return false;
    };
    if !canon_dir.is_dir() {
        return false;
    }
    let Ok(dir_key) = NormalizedPathKey::from_canonical_path(&canon_dir) else {
        return false;
    };
    let target_str = target.to_string_lossy();
    let Ok(resolved_target) = validate_path_without_workspace(&target_str) else {
        return false;
    };
    let Ok(resolved) = resolve_absolute_target(&target_str, &resolved_target) else {
        return false;
    };
    dir_key.relative_subpath(&resolved.ancestor_key).is_some()
}

/// 从已解析的外路径抽取可记住目录：存在目录用其自身，文件或不存在路径回溯到最深已存在祖先目录。
#[must_use]
pub fn extract_external_directory_target(resolved_path: &Path) -> Option<PathBuf> {
    if fs::symlink_metadata(resolved_path).is_ok() {
        let canon = fs::canonicalize(resolved_path).ok()?;
        if canon.is_dir() {
            return Some(strip_display_path(&canon));
        }
        return canon.parent().map(strip_display_path);
    }

    for ancestor in resolved_path.ancestors().skip(1) {
        if fs::symlink_metadata(ancestor).is_ok() {
            let canon = fs::canonicalize(ancestor).ok()?;
            if canon.is_dir() {
                return Some(strip_display_path(&canon));
            }
        }
    }
    None
}

fn normalize_slash_trimmed(path: &Path) -> String {
    let stripped = strip_display_path(path);
    let raw = stripped.to_string_lossy().replace('\\', "/");
    if raw == "/" {
        return raw;
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        format!("{trimmed}/")
    } else if trimmed.is_empty() && raw.starts_with('/') {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn matches_prefix_or_descendant(norm_lower: &str, prefix_lower: &str) -> bool {
    norm_lower == prefix_lower
        || (norm_lower.len() > prefix_lower.len()
            && norm_lower.starts_with(prefix_lower)
            && norm_lower.as_bytes()[prefix_lower.len()] == b'/')
}

/// 判断候选目录是否命中“禁止记住”边界：盘符根、系统根目录、用户家目录或 `protectedPaths`。
#[must_use]
pub fn is_forbidden_remember_directory(dir: &Path, protected_paths: &[String]) -> bool {
    let resolved = match fs::canonicalize(dir) {
        Ok(canon) => {
            if !canon.is_dir() {
                return true;
            }
            strip_display_path(&canon)
        }
        Err(_) => strip_display_path(dir),
    };
    if resolved.parent().is_none() {
        return true;
    }

    let norm = normalize_slash_trimmed(&resolved);
    let norm_lower = norm.to_ascii_lowercase();
    if norm_lower == "/"
        || (norm_lower.len() == 3
            && norm_lower.as_bytes()[0].is_ascii_alphabetic()
            && norm_lower.as_bytes()[1] == b':'
            && norm_lower.as_bytes()[2] == b'/')
    {
        return true;
    }

    for home_var in ["HOME", "USERPROFILE"] {
        if let Some(raw_home) = env::var_os(home_var)
            && !raw_home.is_empty()
        {
            let home_path = PathBuf::from(&raw_home);
            let home_resolved = fs::canonicalize(&home_path)
                .map(|p| strip_display_path(&p))
                .unwrap_or_else(|_| strip_display_path(&home_path));
            if paths_equivalent(&resolved, &home_resolved)
                || normalize_slash_trimmed(&home_resolved).eq_ignore_ascii_case(&norm)
            {
                return true;
            }
        }
    }

    const UNIX_EXACT_FORBIDDEN: &[&str] = &[
        "/var",
        "/private/var",
        "/home",
        "/users",
        "/root",
        "/applications",
        "/library",
    ];
    if UNIX_EXACT_FORBIDDEN.contains(&norm_lower.as_str()) {
        return true;
    }

    const UNIX_TREE_FORBIDDEN: &[&str] = &[
        "/system",
        "/usr",
        "/etc",
        "/private/etc",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/boot",
        "/proc",
        "/sys",
        "/dev",
    ];
    if UNIX_TREE_FORBIDDEN
        .iter()
        .any(|prefix| matches_prefix_or_descendant(&norm_lower, prefix))
    {
        return true;
    }

    let bytes = norm_lower.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let after_drive = &norm_lower[2..];
        if after_drive == "/users" {
            return true;
        }
        const WIN_TREE_FORBIDDEN: &[&str] = &[
            "/windows",
            "/program files",
            "/program files (x86)",
            "/programdata",
        ];
        if WIN_TREE_FORBIDDEN
            .iter()
            .any(|prefix| matches_prefix_or_descendant(after_drive, prefix))
        {
            return true;
        }
    }

    for win_env in [
        "WINDIR",
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
    ] {
        if let Some(val) = env::var_os(win_env)
            && !val.is_empty()
        {
            let env_path = PathBuf::from(&val);
            let env_resolved = fs::canonicalize(&env_path)
                .map(|p| strip_display_path(&p))
                .unwrap_or_else(|_| strip_display_path(&env_path));
            let env_norm_lower = normalize_slash_trimmed(&env_resolved).to_ascii_lowercase();
            if matches_prefix_or_descendant(&norm_lower, &env_norm_lower) {
                return true;
            }
        }
    }

    if !protected_paths.is_empty() {
        let probe = if norm == "/" {
            "/_".to_owned()
        } else {
            format!("{}/_", norm.trim_end_matches('/'))
        };
        if find_denied_path_pattern(protected_paths, false, None, &norm).is_some()
            || find_denied_path_pattern(protected_paths, false, None, &probe).is_some()
        {
            return true;
        }
    }

    false
}

/// 绑定规范化工作区根目录与额外授权目录的路径边界校验器。
#[derive(Debug, Clone)]
pub struct WorkspacePathValidator {
    workspace_root: CanonicalRoot,
    extra_allowed_roots: Vec<CanonicalRoot>,
    extra_display_roots: Vec<PathBuf>,
}

impl WorkspacePathValidator {
    /// 初始化路径边界校验器，并在初始化期规范化工作区根目录与额外授权目录。
    pub fn new(
        workspace_root: impl AsRef<Path>,
        extra_allowed_roots: impl IntoIterator<Item = PathBuf>,
    ) -> Result<Self, SandboxError> {
        let workspace_root = build_canonical_root(workspace_root.as_ref())?;
        let mut extras = Vec::new();
        let mut extra_displays = Vec::new();
        for root in extra_allowed_roots {
            let built = build_canonical_root(&root)?;
            extra_displays.push(built.display.clone());
            extras.push(built);
        }
        Ok(Self {
            workspace_root,
            extra_allowed_roots: extras,
            extra_display_roots: extra_displays,
        })
    }

    /// 返回规范化后的主工作区根目录（Windows 已去除 `\\?\` 前缀）。
    #[must_use]
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root.display
    }

    /// 返回规范化后的额外授权根目录列表。
    #[must_use]
    pub fn extra_allowed_roots(&self) -> &[PathBuf] {
        &self.extra_display_roots
    }

    /// 校验单个原始路径字符串是否安全落于工作区边界内。
    #[must_use]
    pub fn validate(&self, raw_path: &str) -> PathCheckOutcome {
        let resolved = match classify_raw_path(raw_path) {
            RawPathKind::Invalid(violation) => return PathCheckOutcome::Violation(violation),
            RawPathKind::WindowsAbsolute(abs) => {
                if cfg!(windows) {
                    resolve_absolute_target(raw_path, Path::new(abs))
                } else {
                    // 非 Windows 宿主禁止将 Windows 盘符绝对路径当作相对路径拼入工作区
                    Err(PathViolation::OutsideWorkspace {
                        resolved: abs.to_owned(),
                    })
                }
            }
            RawPathKind::UnixAbsolute(abs) => {
                if cfg!(windows) {
                    // Windows 上单 `/` 开头表示当前盘符根相对路径，依赖进程盘符上下文
                    Err(PathViolation::DriveRelativePath {
                        raw: raw_path.to_owned(),
                    })
                } else {
                    resolve_absolute_target(raw_path, Path::new(abs))
                }
            }
            RawPathKind::Relative(rel) => resolve_from_base(
                raw_path,
                self.workspace_root.canonical.clone(),
                Path::new(rel),
            ),
        };
        match resolved {
            Ok(target) => self.classify_resolved_target(target),
            Err(violation) => PathCheckOutcome::Violation(violation),
        }
    }

    fn classify_resolved_target(&self, target: ResolvedTargetPath) -> PathCheckOutcome {
        let roots = std::iter::once(&self.workspace_root).chain(self.extra_allowed_roots.iter());
        for root in roots {
            if let Some(mut rel_prefix) = root.match_key.relative_subpath(&target.ancestor_key) {
                for seg in &target.tail {
                    let seg_str = seg.to_string_lossy();
                    if !rel_prefix.is_empty() {
                        rel_prefix.push('/');
                    }
                    rel_prefix.push_str(&seg_str);
                }
                return PathCheckOutcome::InsideWorkspace {
                    resolved_path: target.resolved_display,
                    relative_path: rel_prefix,
                    exists: target.exists,
                };
            }
        }

        PathCheckOutcome::Violation(PathViolation::OutsideWorkspace {
            resolved: target.resolved_display.to_string_lossy().into_owned(),
        })
    }
}
