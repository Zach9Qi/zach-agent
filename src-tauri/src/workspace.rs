//! 按会话绑定工作区根目录的路径校验与规范化薄适配（见 ADR-0012 第 3 节、ADR-0020 第 1 节）。
//!
//! 全部跨平台原始路径分类、Windows `\\?\` 剥离与二次命名空间核验委托 `workspace-sandbox`，
//! 本模块仅将 `SandboxError` 映射为 `IpcErrorCode::InvalidWorkspace`。

use workspace_sandbox::{SandboxError, canonicalize_workspace_root};

use crate::dto::IpcError;

/// 校验并规范化会话绑定的本地工作区根目录。
///
/// 失败一律返回 `IpcErrorCode::InvalidWorkspace`（`"INVALID_WORKSPACE"`），供前端内联提供重选或解除绑定入口。
pub fn validate_and_canonicalize_workspace_root(raw: &str) -> Result<String, IpcError> {
    canonicalize_workspace_root(raw).map_err(|err| match err {
        SandboxError::InvalidWorkspaceRoot { reason, .. } => IpcError::invalid_workspace(reason),
    })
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
