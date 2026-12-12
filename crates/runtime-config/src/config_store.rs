//! `app_config_dir` 下三份持久化 JSON 配置文件的路径组装与原子落盘原语（契约见 ADR-0021 第 1 节）。
//!
//! 约束：
//! - 配置文件统一位于 `app_config_dir` 下：`providers.json`、`settings.json`、`policy.json`；
//! - 原子写采用“同目录唯一临时文件 + `sync_all` + 关闭句柄 + `rename`”，兼容 Windows 文件锁且不留残留临时文件。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::ignore_cleanup_err;

use runtime_dto::IpcError;

/// 非敏感服务商连接配置文件名（存放于 `app_config_dir` 下）。
pub const PROVIDERS_CONFIG_FILENAME: &str = "providers.json";

/// 通用运行偏好配置文件名（存放于 `app_config_dir` 下）。
pub const SETTINGS_CONFIG_FILENAME: &str = "settings.json";

/// 持久化安全策略文件名（存放于 `app_config_dir` 下）。
pub const POLICY_CONFIG_FILENAME: &str = "policy.json";

/// `app_config_dir` 下的三份配置文件路径集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    pub providers: PathBuf,
    pub settings: PathBuf,
    pub policy: PathBuf,
}

impl ConfigPaths {
    /// 根据配置根目录构造三份配置文件的完整路径。
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            providers: dir.join(PROVIDERS_CONFIG_FILENAME),
            settings: dir.join(SETTINGS_CONFIG_FILENAME),
            policy: dir.join(POLICY_CONFIG_FILENAME),
        }
    }
}

/// 通用的同目录临时文件写 + `sync_all` + 关闭句柄 + `rename` 原子替换写入。
pub(crate) fn write_json_atomic(
    path: &Path,
    file_label: &str,
    payload: &[u8],
) -> Result<(), IpcError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| {
        IpcError::storage_error(format!("创建配置目录 `{}` 失败：{err}", parent.display()))
    })?;

    let (tmp_path, mut tmp_file) = create_unique_temp_file(parent, file_label)?;
    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(payload)?;
        tmp_file.write_all(b"\n")?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    // Windows 上 rename 目标前必须先关闭临时文件句柄，否则会触发共享冲突。
    drop(tmp_file);

    if let Err(err) = write_res {
        ignore_cleanup_err(fs::remove_file(&tmp_path));
        return Err(IpcError::storage_error(format!(
            "写入 {file_label} 临时文件失败：{err}"
        )));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        ignore_cleanup_err(fs::remove_file(&tmp_path));
        return Err(IpcError::storage_error(format!(
            "原子替换 {file_label} 失败：{err}"
        )));
    }
    Ok(())
}

fn create_unique_temp_file(
    parent: &Path,
    file_label: &str,
) -> Result<(PathBuf, fs::File), IpcError> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_label}.tmp.{pid}.{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(IpcError::storage_error(format!(
                    "创建 {file_label} 临时文件失败：{err}"
                )));
            }
        }
    }
    Err(IpcError::storage_error(format!(
        "创建 {file_label} 临时文件重试次数超限"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_paths_in_dir_builds_three_config_file_paths() {
        let base = Path::new("/tmp/zach-agent-cfg");
        let paths = ConfigPaths::in_dir(base);
        assert_eq!(paths.providers, base.join("providers.json"));
        assert_eq!(paths.settings, base.join("settings.json"));
        assert_eq!(paths.policy, base.join("policy.json"));
    }

    #[test]
    fn write_json_atomic_writes_replaces_and_leaves_no_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "zach-agent-config-store-unit-{}",
            std::process::id()
        ));
        let target = dir.join("nested").join("settings.json");
        let _ = fs::remove_dir_all(&dir);

        write_json_atomic(&target, SETTINGS_CONFIG_FILENAME, br#"{"maxSteps":10}"#).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"maxSteps\":10}\n");

        write_json_atomic(&target, SETTINGS_CONFIG_FILENAME, br#"{"maxSteps":40}"#).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"maxSteps\":40}\n");

        let names: Vec<String> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
