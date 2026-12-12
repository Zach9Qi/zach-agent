//! 同目录唯一临时文件 + `sync_all` + 保留权限 + 关闭句柄 + 原子 `rename` 写盘原语。
//!
//! 供 `edit` 与 `write` 共用：
//! - 严禁直接 `File::create` 就地截断目标文件，避免中途 I/O 失败或进程中止留下半截损坏文件；
//! - 在目标同目录创建 `create_new(true)` 唯一隐藏临时文件，写入并 `sync_all` 刷盘；
//! - 若目标已存在且为普通文件，在 Unix 上先以受限权限 `0o600` 创建临时文件再还原原文件权限位，
//!   Windows 保持非只读语义（只读目标由 `rename` 拒绝且不破坏原文件）；
//! - 显式 `drop` 关闭临时文件句柄后再 `fs::rename` 原子替换（兼容 Windows 文件锁）；
//! - 任意步骤失败均尽力清理临时文件，确保目标原内容不受破坏且父目录无残留 `.tmp`。

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::ignore_cleanup_err;

const MAX_TEMP_CREATE_ATTEMPTS: usize = 64;
static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 以同目录临时文件落盘刷盘后原子 `rename` 的方式写入 `bytes` 至 `path`。
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Err(format!("目标路径缺少合法父目录: {}", path.display()));
    };

    #[cfg(unix)]
    let existing_perms = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Some(meta.permissions()),
        _ => None,
    };

    #[cfg(unix)]
    let (tmp_path, mut tmp_file) = create_unique_temp_file(parent, existing_perms.is_some())?;
    #[cfg(not(unix))]
    let (tmp_path, mut tmp_file) = create_unique_temp_file(parent)?;

    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(bytes)?;
        #[cfg(unix)]
        if let Some(perms) = existing_perms {
            tmp_file.set_permissions(perms)?;
        }
        tmp_file.sync_all()?;
        Ok(())
    })();
    // Windows 上 rename 前必须先关闭临时文件句柄，否则会触发共享冲突。
    drop(tmp_file);

    if let Err(err) = write_res {
        ignore_cleanup_err(fs::remove_file(&tmp_path));
        return Err(format!("写入临时文件失败: {err}"));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        ignore_cleanup_err(fs::remove_file(&tmp_path));
        return Err(format!("原子替换目标文件失败: {err}"));
    }

    Ok(())
}

fn create_unique_temp_file(
    parent: &Path,
    #[cfg(unix)] restrictive_mode: bool,
) -> Result<(PathBuf, File), String> {
    let pid = std::process::id();
    for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
        let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".zach-write.tmp.{pid}.{seq}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if restrictive_mode {
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!("创建临时文件失败: {err}"));
            }
        }
    }
    Err("创建临时文件重试次数超限".to_owned())
}

#[cfg(test)]
mod tests;
