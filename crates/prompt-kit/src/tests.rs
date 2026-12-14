#![cfg(test)]

use std::fs;
use std::path::Path;
#[cfg(windows)]
use std::process::Command;

#[path = "tests/core_and_presets.rs"]
mod core_and_presets;
#[path = "tests/security_and_budget.rs"]
mod security_and_budget;
#[path = "tests/skill_import.rs"]
mod skill_import;
#[path = "tests/skills_and_tools.rs"]
mod skills_and_tools;
#[path = "tests/templates_and_store.rs"]
mod templates_and_store;

pub(crate) fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("创建测试父目录应成功");
    }
    fs::write(path, content).expect("写入测试文件应成功");
}

pub(crate) fn create_dir_link(link_path: &Path, target: &Path) {
    if let Some(parent) = link_path.parent() {
        fs::create_dir_all(parent).expect("创建链接父目录应成功");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link_path).expect("Unix 创建目录符号链接应成功");
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_dir(target, link_path) {
            Ok(()) => {}
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied
                    || err.raw_os_error() == Some(1314) =>
            {
                let link_win = link_path.to_string_lossy().replace('/', "\\");
                let target_win = target.to_string_lossy().replace('/', "\\");
                let status = Command::new("cmd")
                    .args(["/C", "mklink", "/J", &link_win, &target_win])
                    .status()
                    .expect("调用 cmd mklink /J 应成功");
                assert!(
                    status.success(),
                    "mklink /J 创建目录联接失败: {} -> {}",
                    link_path.display(),
                    target.display()
                );
            }
            Err(err) => panic!(
                "创建 Windows 目录符号链接失败 ({} -> {}): {err}",
                link_path.display(),
                target.display()
            ),
        }
    }
}

pub(crate) fn create_dangling_link(link_path: &Path, scratch_parent: &Path) {
    if let Some(parent) = link_path.parent() {
        fs::create_dir_all(parent).expect("创建链接父目录应成功");
    }
    #[cfg(unix)]
    {
        let nonexistent = scratch_parent.join("never_existed_target");
        std::os::unix::fs::symlink(&nonexistent, link_path).expect("Unix 创建悬空符号链接应成功");
    }
    #[cfg(windows)]
    {
        let transient_target = scratch_parent.join("transient_junction_target");
        fs::create_dir_all(&transient_target).expect("创建临时联接目标目录应成功");
        create_dir_link(link_path, &transient_target);
        fs::remove_dir(&transient_target).expect("删除联接目标制造悬空重解析点应成功");
    }
}

/// 尝试创建文件符号链接；在未开启开发者模式的非管理员 Windows 上可能因权限不足（1314）返回 `false`。
pub(crate) fn try_create_file_link(link_path: &Path, target: &Path) -> bool {
    if let Some(parent) = link_path.parent() {
        fs::create_dir_all(parent).expect("创建文件链接父目录应成功");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link_path).expect("Unix 创建文件符号链接应成功");
        true
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_file(target, link_path) {
            Ok(()) => true,
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied
                    || err.raw_os_error() == Some(1314) =>
            {
                false
            }
            Err(err) => panic!(
                "创建 Windows 文件符号链接失败 ({} -> {}): {err}",
                link_path.display(),
                target.display()
            ),
        }
    }
}
