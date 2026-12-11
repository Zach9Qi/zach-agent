//! 文件沙箱 I/O 前二次核对、祖先链安全建目录与边界复核裁决。

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use workspace_sandbox::{PathCheckOutcome, PathViolation};

use super::{
    FsSandbox, OutsidePolicy, ResolvedTarget, is_symlink_or_reparse_link, paths_equivalent,
    strip_display_path,
};

impl FsSandbox {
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
