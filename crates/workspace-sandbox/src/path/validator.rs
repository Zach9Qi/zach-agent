//! 工作区边界校验器：规范化根目录、逐组件符号链接展开与不存在尾部祖先回溯。

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::error::SandboxError;

use super::display::strip_display_path;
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
        match classify_raw_path(raw_path) {
            RawPathKind::Invalid(violation) => PathCheckOutcome::Violation(violation),
            RawPathKind::WindowsAbsolute(abs) => {
                if cfg!(windows) {
                    self.validate_absolute_path(raw_path, Path::new(abs))
                } else {
                    // 非 Windows 宿主禁止将 Windows 盘符绝对路径当作相对路径拼入工作区
                    PathCheckOutcome::Violation(PathViolation::OutsideWorkspace {
                        resolved: abs.to_owned(),
                    })
                }
            }
            RawPathKind::UnixAbsolute(abs) => {
                if cfg!(windows) {
                    // Windows 上单 `/` 开头表示当前盘符根相对路径，依赖进程盘符上下文
                    PathCheckOutcome::Violation(PathViolation::DriveRelativePath {
                        raw: raw_path.to_owned(),
                    })
                } else {
                    self.validate_absolute_path(raw_path, Path::new(abs))
                }
            }
            RawPathKind::Relative(rel) => self.validate_from_base(
                raw_path,
                self.workspace_root.canonical.clone(),
                Path::new(rel),
            ),
        }
    }

    /// 校验绝对路径：已存在时直接 `canonicalize`；不存在时若含 `..` 走逐组件规范推进，
    /// 否则回溯至最深已存在祖先节点做 `canonicalize` 并验证尾部片段无穿越分量。
    fn validate_absolute_path(&self, raw_path: &str, target: &Path) -> PathCheckOutcome {
        match fs::symlink_metadata(target) {
            Ok(_) => match fs::canonicalize(target) {
                Ok(canon) => self.finish_with_ancestor(&canon, &[], true, raw_path),
                Err(_) => PathCheckOutcome::Violation(PathViolation::DanglingSymlink {
                    raw: raw_path.to_owned(),
                }),
            },
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let has_parent_dir = target
                    .components()
                    .any(|c| matches!(c, Component::ParentDir));
                if has_parent_dir {
                    self.validate_absolute_with_parent_dirs(raw_path, target)
                } else {
                    self.validate_nonexistent_by_ancestor_walk(raw_path, target)
                }
            }
            Err(err) => PathCheckOutcome::Violation(PathViolation::Unresolvable {
                raw: raw_path.to_owned(),
                detail: err.to_string(),
            }),
        }
    }

    /// 对不含 `..` 的不存在绝对路径回溯查找最深已存在祖先（每步使用 `symlink_metadata` 以捕获悬空链接）。
    fn validate_nonexistent_by_ancestor_walk(
        &self,
        raw_path: &str,
        target: &Path,
    ) -> PathCheckOutcome {
        let mut components: Vec<Component<'_>> = target.components().collect();
        let mut tail_rev: Vec<OsString> = Vec::new();

        while let Some(last) = components.pop() {
            match last {
                Component::Normal(seg) => tail_rev.push(seg.to_os_string()),
                Component::CurDir => continue,
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return PathCheckOutcome::Violation(
                        PathViolation::TraversalInNonExistentTail {
                            raw: raw_path.to_owned(),
                        },
                    );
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
                            return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                                raw: raw_path.to_owned(),
                                detail: format!(
                                    "最深已存在祖先 `{}` 不是目录",
                                    strip_display_path(&canon_ancestor).display()
                                ),
                            });
                        }
                        tail_rev.reverse();
                        return self.finish_with_ancestor(
                            &canon_ancestor,
                            &tail_rev,
                            false,
                            raw_path,
                        );
                    }
                    Err(_) => {
                        return PathCheckOutcome::Violation(PathViolation::DanglingSymlink {
                            raw: raw_path.to_owned(),
                        });
                    }
                },
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => {
                    return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                        raw: raw_path.to_owned(),
                        detail: err.to_string(),
                    });
                }
            }
        }

        PathCheckOutcome::Violation(PathViolation::OutsideWorkspace {
            resolved: raw_path.to_owned(),
        })
    }

    /// 对含 `..` 的不存在绝对路径从根前缀开始逐组件规范推进，防止软链接与 `..` 折叠顺序歧义。
    fn validate_absolute_with_parent_dirs(
        &self,
        raw_path: &str,
        target: &Path,
    ) -> PathCheckOutcome {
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

        let canon_root = match fs::canonicalize(&root_base) {
            Ok(p) => p,
            Err(err) => {
                return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                    raw: raw_path.to_owned(),
                    detail: format!("无法规范化根路径 `{}`: {err}", root_base.display()),
                });
            }
        };

        self.validate_from_base(raw_path, canon_root, &remaining)
    }

    /// 从已规范化的真实基目录出发逐组件推进：
    /// - 已存在分量每步 `symlink_metadata` + `canonicalize`（立刻展开软链接并捕获悬空链接）；
    /// - 进入未存在尾部后仅允许纯 `Normal` 分量，严禁 `..`、根路径或盘符前缀。
    fn validate_from_base(
        &self,
        raw_path: &str,
        mut cur: PathBuf,
        rel_path: &Path,
    ) -> PathCheckOutcome {
        let mut tail: Vec<OsString> = Vec::new();
        let mut entered_nonexistent = false;

        for comp in rel_path.components() {
            match comp {
                Component::CurDir => {}
                Component::Prefix(_) | Component::RootDir => {
                    return PathCheckOutcome::Violation(
                        PathViolation::TraversalInNonExistentTail {
                            raw: raw_path.to_owned(),
                        },
                    );
                }
                Component::ParentDir => {
                    if entered_nonexistent {
                        return PathCheckOutcome::Violation(
                            PathViolation::TraversalInNonExistentTail {
                                raw: raw_path.to_owned(),
                            },
                        );
                    }
                    // `cur` 已是经 `fs::canonicalize` 展开软链接后的规范绝对路径；
                    // 直接取 `cur.parent()` 避免在 Windows 逐字路径 `\\?\...` 末尾拼接 `..` 导致 API 失败。
                    if let Some(parent) = cur.parent() {
                        match fs::canonicalize(parent) {
                            Ok(canon) => cur = canon,
                            Err(err) => {
                                return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                                    raw: raw_path.to_owned(),
                                    detail: err.to_string(),
                                });
                            }
                        }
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
                                return PathCheckOutcome::Violation(
                                    PathViolation::DanglingSymlink {
                                        raw: raw_path.to_owned(),
                                    },
                                );
                            }
                        },
                        Err(err) if err.kind() == ErrorKind::NotFound => {
                            if !cur.is_dir() {
                                return PathCheckOutcome::Violation(PathViolation::Unresolvable {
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
                            return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                                raw: raw_path.to_owned(),
                                detail: err.to_string(),
                            });
                        }
                    }
                }
            }
        }

        self.finish_with_ancestor(&cur, &tail, !entered_nonexistent, raw_path)
    }

    fn finish_with_ancestor(
        &self,
        canonical_ancestor: &Path,
        tail: &[OsString],
        exists: bool,
        raw_path: &str,
    ) -> PathCheckOutcome {
        let ancestor_key = match NormalizedPathKey::from_canonical_path(canonical_ancestor) {
            Ok(key) => key,
            Err(detail) => {
                return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                    raw: raw_path.to_owned(),
                    detail,
                });
            }
        };

        let mut resolved_display = strip_display_path(canonical_ancestor);
        for seg in tail {
            resolved_display.push(seg);
        }

        let roots = std::iter::once(&self.workspace_root).chain(self.extra_allowed_roots.iter());
        for root in roots {
            if let Some(mut rel_prefix) = root.match_key.relative_subpath(&ancestor_key) {
                for seg in tail {
                    let seg_str = seg.to_string_lossy();
                    if !rel_prefix.is_empty() {
                        rel_prefix.push('/');
                    }
                    rel_prefix.push_str(&seg_str);
                }
                return PathCheckOutcome::InsideWorkspace {
                    resolved_path: resolved_display,
                    relative_path: rel_prefix,
                    exists,
                };
            }
        }

        PathCheckOutcome::Violation(PathViolation::OutsideWorkspace {
            resolved: resolved_display.to_string_lossy().into_owned(),
        })
    }
}
