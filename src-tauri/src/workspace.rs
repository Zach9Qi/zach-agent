//! 按会话绑定工作区根目录的路径校验与规范化（见 ADR-0012 第 3 节）。
//!
//! 拒绝空串、空白、`\0`、控制字符、相对路径、Windows 驱动器相对路径、UNC 网络路径与设备命名空间路径；
//! 经 `fs::canonicalize` 展开符号链接并核验 `is_dir()`，Windows 上剥离 `\\?\` 逐字长路径前缀，
//! 同时在规范化后二次校验目标非 UNC/设备路径以拦截指向网络共享的符号链接。

use std::fs;
use std::path::Path;

use approval_policy::strip_windows_verbatim_drive_prefix;

use crate::dto::IpcError;

fn is_windows_drive_absolute(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn is_windows_drive_relative(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || (bytes[2] != b'\\' && bytes[2] != b'/'))
}

fn starts_with_unc_keyword(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    bytes.len() >= 4
        && bytes[0..3].eq_ignore_ascii_case(b"UNC")
        && (bytes[3] == b'\\' || bytes[3] == b'/')
}

fn has_unc_or_device_prefix(path: &str) -> bool {
    if path.starts_with(r"\\.\") || path.starts_with("//./") || path.starts_with(r"\??\") {
        return true;
    }
    if let Some(rest) = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
    {
        return starts_with_unc_keyword(rest) || !is_windows_drive_absolute(rest);
    }
    path.starts_with(r"\\") || path.starts_with("//")
}

/// 校验并规范化会话绑定的本地工作区根目录。
///
/// 失败一律返回 `IpcErrorCode::InvalidWorkspace`（`"INVALID_WORKSPACE"`），供前端内联提供重选或解除绑定入口。
pub fn validate_and_canonicalize_workspace_root(raw: &str) -> Result<String, IpcError> {
    if raw.trim().is_empty() {
        return Err(IpcError::invalid_workspace("工作区路径不能为空"));
    }
    if raw.contains('\0') {
        return Err(IpcError::invalid_workspace(
            "工作区路径包含非法空字符 (\\0)",
        ));
    }
    if raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_workspace("工作区路径包含非法控制字符"));
    }

    // 1. 设备命名空间（\\.\、//./、\??\）
    if raw.starts_with(r"\\.\") || raw.starts_with("//./") || raw.starts_with(r"\??\") {
        return Err(IpcError::invalid_workspace(
            "不允许将设备命名空间路径设为工作区",
        ));
    }

    // 2. 逐字长路径前缀 \\?\ 或 //?/（仅 Windows 盘符绝对路径允许剥离继续校验，UNC 与其他命名空间一律拦截）
    let candidate = if let Some(rest) = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
    {
        if starts_with_unc_keyword(rest) {
            return Err(IpcError::invalid_workspace(
                "不允许将 UNC 网络路径设为工作区",
            ));
        }
        if is_windows_drive_absolute(rest) {
            if cfg!(windows) {
                rest
            } else {
                return Err(IpcError::invalid_workspace(
                    "工作区路径必须是当前操作系统的绝对路径",
                ));
            }
        } else {
            return Err(IpcError::invalid_workspace(
                "不允许将设备或非法逐字路径设为工作区",
            ));
        }
    } else if raw.starts_with(r"\\") || raw.starts_with("//") {
        // 3. UNC 网络路径
        return Err(IpcError::invalid_workspace(
            "不允许将 UNC 网络路径设为工作区",
        ));
    } else if is_windows_drive_absolute(raw) {
        if cfg!(windows) {
            raw
        } else {
            return Err(IpcError::invalid_workspace(
                "工作区路径必须是当前操作系统的绝对路径",
            ));
        }
    } else if is_windows_drive_relative(raw) || raw.starts_with('\\') {
        // 4. Windows 驱动器相对路径（C:foo / C: / \Windows）
        return Err(IpcError::invalid_workspace(
            "不允许将驱动器相对路径设为工作区，请使用完整绝对路径",
        ));
    } else if raw.starts_with('/') {
        if cfg!(windows) {
            return Err(IpcError::invalid_workspace(
                "Windows 下工作区路径必须包含盘符绝对路径",
            ));
        }
        raw
    } else {
        // 5. 相对路径
        return Err(IpcError::invalid_workspace(
            "工作区路径必须是绝对路径，不支持相对路径",
        ));
    };

    let canonical = fs::canonicalize(Path::new(candidate))
        .map_err(|err| IpcError::invalid_workspace(format!("工作区目录不存在或无法访问: {err}")))?;
    if !canonical.is_dir() {
        return Err(IpcError::invalid_workspace("所选工作区路径不是有效目录"));
    }
    let canon_str = canonical
        .to_str()
        .ok_or_else(|| IpcError::invalid_workspace("工作区路径包含无效 UTF-8 字符"))?;
    let stripped = strip_windows_verbatim_drive_prefix(canon_str);
    if stripped.trim().is_empty() || stripped.contains('\0') || has_unc_or_device_prefix(stripped) {
        return Err(IpcError::invalid_workspace(
            "规范化后的工作区路径落在不受支持的网络或设备命名空间内",
        ));
    }
    Ok(stripped.to_owned())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::dto::IpcErrorCode;

    use super::validate_and_canonicalize_workspace_root;

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zach-agent-ws-unit-{tag}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("创建临时目录失败");
        dir
    }

    #[test]
    fn rejects_empty_nul_relative_unc_device_and_missing_paths() {
        let dir = temp_dir("invalid");
        let file = dir.join("note.txt");
        fs::write(&file, "hi").expect("写入测试文件失败");
        let missing = dir.join("does-not-exist");

        for bad in [
            "",
            "   ",
            "relative/path",
            ".",
            "../parent",
            "C:relative",
            "C:",
            r"\Windows\System32",
            r"\\server\share\repo",
            "//server/share/repo",
            r"\\?\UNC\server\share\repo",
            r"\\.\PhysicalDrive0",
            r"\??\C:\Windows",
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\",
            "/tmp/has\0nul",
            "/tmp/has\nnewline",
            file.to_str().expect("UTF-8 路径"),
            missing.to_str().expect("UTF-8 路径"),
        ] {
            let err = validate_and_canonicalize_workspace_root(bad)
                .expect_err(&format!("路径 `{bad}` 必须被拒绝"));
            assert_eq!(
                err.code,
                IpcErrorCode::InvalidWorkspace,
                "路径 `{bad}` 应返回 INVALID_WORKSPACE，实际：{err:?}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn canonicalizes_valid_directory_and_strips_windows_verbatim_prefix() {
        let dir = temp_dir("valid");
        let sub = dir.join("repo");
        fs::create_dir_all(&sub).expect("创建子目录失败");

        let with_dotdot = sub.join("..").join("repo");
        let canonical =
            validate_and_canonicalize_workspace_root(with_dotdot.to_str().expect("UTF-8 路径"))
                .expect("有效目录应通过校验");

        assert!(
            !canonical.starts_with(r"\\?\"),
            "返回路径不得残留 Windows 逐字前缀：{canonical}"
        );
        assert!(PathBuf::from(&canonical).is_dir());

        #[cfg(windows)]
        {
            let verbatim = format!(r"\\?\{canonical}");
            let from_verbatim = validate_and_canonicalize_workspace_root(&verbatim)
                .expect("带 \\\\?\\ 前缀的有效盘符目录应剥离前缀后通过");
            assert_eq!(from_verbatim, canonical);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
