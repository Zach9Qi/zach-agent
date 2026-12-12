#![cfg(test)]

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use super::{
    PathCheckOutcome, PathViolation, WindowsLexicalOutcome, WorkspacePathValidator,
    canonicalize_workspace_root, extract_external_directory_target,
    is_forbidden_remember_directory, is_path_within_directory, paths_equivalent, snapshot_path_key,
    strip_display_path, strip_windows_verbatim_drive_prefix, validate_path_without_workspace,
    validate_windows_path_lexical, workspace_roots_equivalent,
};

#[test]
fn strip_verbatim_preserves_unc_and_strips_drive_prefix() {
    assert_eq!(
        strip_windows_verbatim_drive_prefix(r"\\?\C:\workspace\a"),
        r"C:\workspace\a"
    );
    assert_eq!(
        strip_windows_verbatim_drive_prefix(r"\\?\c:/workspace/a"),
        r"c:/workspace/a"
    );
    assert_eq!(
        strip_windows_verbatim_drive_prefix(r"\\?\UNC\server\share\x"),
        r"\\?\UNC\server\share\x"
    );
    assert_eq!(
        strip_windows_verbatim_drive_prefix(r"\\.\PhysicalDrive0"),
        r"\\.\PhysicalDrive0"
    );
}

#[test]
fn snapshot_path_key_and_workspace_roots_equivalent_normalize_platform_paths() {
    #[cfg(windows)]
    {
        let a = Path::new(r"\\?\C:\Workspace\src/main.rs");
        let b = Path::new(r"c:\workspace\SRC\main.rs");
        assert_eq!(snapshot_path_key(a), snapshot_path_key(b));
        assert!(paths_equivalent(a, b));
        assert!(workspace_roots_equivalent(
            Path::new(r"\\?\C:\Workspace"),
            Path::new(r"c:/workspace")
        ));
        assert!(!workspace_roots_equivalent(
            Path::new(r"C:\Workspace"),
            Path::new(r"D:\Workspace")
        ));
    }
    #[cfg(not(windows))]
    {
        let a = Path::new("/tmp/workspace/src/main.rs");
        let b = Path::new("/tmp/workspace/src/main.rs");
        assert_eq!(snapshot_path_key(a), "/tmp/workspace/src/main.rs");
        assert!(paths_equivalent(a, b));
        assert!(workspace_roots_equivalent(a, b));
        assert!(!workspace_roots_equivalent(a, Path::new("/tmp/other")));
    }
}

#[test]
fn windows_lexical_boundary_handles_case_verbatim_unc_device_and_drive_relative() {
    let root = r"\\?\C:\workspace";

    match validate_windows_path_lexical(root, r"\\?\C:\workspace\a") {
        WindowsLexicalOutcome::InsideWorkspace { relative_path, .. } => {
            assert_eq!(relative_path, "a");
        }
        other => panic!("带 \\\\?\\ 前缀的工作区内路径应通过: {other:?}"),
    }

    match validate_windows_path_lexical(root, r"c:\WORKSPACE\a") {
        WindowsLexicalOutcome::InsideWorkspace { relative_path, .. } => {
            assert_eq!(relative_path, "a");
        }
        other => panic!("盘符与分量大小写差异应通过: {other:?}"),
    }

    match validate_windows_path_lexical(r"C:\workspace", r"src/main.rs") {
        WindowsLexicalOutcome::InsideWorkspace { relative_path, .. } => {
            assert_eq!(relative_path, "src/main.rs");
        }
        other => panic!("相对路径应基于工作区解析: {other:?}"),
    }

    // 防字符串前缀子串绕过（C:\workspace_evil 不是 C:\workspace 子目录）
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", r"c:\WORKSPACE_evil\a"),
        WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace { .. })
    ));

    // 跨盘符
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", r"D:\workspace\a"),
        WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace { .. })
    ));

    // 驱动器相对路径、当前盘符根相对路径
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", "C:rel.txt"),
        WindowsLexicalOutcome::Violation(PathViolation::DriveRelativePath { .. })
    ));
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", "C:"),
        WindowsLexicalOutcome::Violation(PathViolation::DriveRelativePath { .. })
    ));
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", r"\Windows\System32"),
        WindowsLexicalOutcome::Violation(PathViolation::DriveRelativePath { .. })
    ));

    // UNC 网络路径
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", r"\\server\share\x"),
        WindowsLexicalOutcome::Violation(PathViolation::UncPath { .. })
    ));
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", r"\\?\UNC\server\share\x"),
        WindowsLexicalOutcome::Violation(PathViolation::UncPath { .. })
    ));

    // 设备路径
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", r"\\.\PhysicalDrive0"),
        WindowsLexicalOutcome::Violation(PathViolation::DevicePath { .. })
    ));
    assert!(matches!(
        validate_windows_path_lexical(r"C:\workspace", r"\\?\GLOBALROOT\Device\Harddisk0"),
        WindowsLexicalOutcome::Violation(PathViolation::DevicePath { .. })
    ));
}

#[test]
fn validator_rejects_empty_null_and_windows_special_namespaces_on_all_platforms() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let validator = WorkspacePathValidator::new(temp.path(), Vec::new()).expect("初始化失败");

    assert!(matches!(
        validator.validate(""),
        PathCheckOutcome::Violation(PathViolation::EmptyPath)
    ));
    assert!(matches!(
        validator.validate("   \t  "),
        PathCheckOutcome::Violation(PathViolation::ControlChar)
    ));
    assert!(matches!(
        validator.validate("   "),
        PathCheckOutcome::Violation(PathViolation::EmptyPath)
    ));
    assert!(matches!(
        validator.validate("src/a\0b.rs"),
        PathCheckOutcome::Violation(PathViolation::NullByte)
    ));
    assert!(matches!(
        validator.validate("src/a\nb.rs"),
        PathCheckOutcome::Violation(PathViolation::ControlChar)
    ));
    assert!(matches!(
        validator.validate("src/a\x1bb.rs"),
        PathCheckOutcome::Violation(PathViolation::ControlChar)
    ));
    assert!(PathViolation::EmptyPath.is_hard_deny());
    assert!(PathViolation::ControlChar.is_hard_deny());
    assert!(matches!(
        validator.validate("C:rel.txt"),
        PathCheckOutcome::Violation(PathViolation::DriveRelativePath { .. })
    ));
    assert!(matches!(
        validator.validate(r"\\server\share\x"),
        PathCheckOutcome::Violation(PathViolation::UncPath { .. })
    ));
    assert!(matches!(
        validator.validate(r"\\?\UNC\server\share\x"),
        PathCheckOutcome::Violation(PathViolation::UncPath { .. })
    ));
    assert!(matches!(
        validator.validate(r"\\.\PhysicalDrive0"),
        PathCheckOutcome::Violation(PathViolation::DevicePath { .. })
    ));
}

#[test]
fn canonicalize_workspace_root_rejects_blank_control_relative_and_accepts_dir() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let file = temp.path().join("file.txt");
    fs::write(&file, "x").expect("写入文件失败");
    for bad in [
        "",
        "   ",
        "relative/dir",
        "/tmp/has\0nul",
        "/tmp/has\nnewline",
        "C:rel",
        r"\\server\share\repo",
        r"\\.\PhysicalDrive0",
        file.to_str().expect("UTF-8 路径"),
    ] {
        assert!(
            canonicalize_workspace_root(bad).is_err(),
            "非法工作区根 `{bad}` 必须被拒绝"
        );
    }

    let ok = canonicalize_workspace_root(temp.path().to_str().expect("UTF-8 路径"))
        .expect("合法临时目录应通过规范化");
    assert!(!ok.starts_with(r"\\?\"));
}

#[test]
fn validator_rejects_nonexistent_or_file_workspace_root() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let file = temp.path().join("not_a_dir.txt");
    fs::write(&file, "x").expect("写入文件失败");
    assert!(WorkspacePathValidator::new(&file, Vec::new()).is_err());
    assert!(WorkspacePathValidator::new(temp.path().join("missing"), Vec::new()).is_err());
}

#[test]
fn windows_lexical_and_runtime_reject_ntfs_ads_trailing_dot_space_and_fold_unicode_case() {
    let root = r"C:\workspace";
    for bad in [
        r".env::$DATA",
        r"secrets/key.pem:stream",
        r"C:\workspace\.env::$DATA",
        r"\\?\C:\workspace\secret.key:$DATA",
        r"C:\workspace\sub:ads\file.txt",
        r".env.",
        r"secret.pem ",
        r"secret.pem..",
        r"sub.\secret.pem",
        r"sub \secret.pem",
        r"...",
        r"C:\workspace\secret.pem.",
        r"C:\workspace\secret.pem ",
    ] {
        let outcome = validate_windows_path_lexical(root, bad);
        assert!(
            matches!(
                &outcome,
                WindowsLexicalOutcome::Violation(v @ PathViolation::InvalidPathSegment { .. })
                    if v.is_hard_deny()
            ),
            "Windows 词法校验必须硬拒绝 `{bad}`，实际: {outcome:?}"
        );
    }

    // 合法 `.`、`..` 与盘符路径继续放行；Unicode 大小写变体应视为工作区内等价目录。
    assert!(matches!(
        validate_windows_path_lexical(root, r"sub\.\file.txt"),
        WindowsLexicalOutcome::InsideWorkspace { ref relative_path, .. } if relative_path == "sub/file.txt"
    ));
    assert!(matches!(
        validate_windows_path_lexical(r"C:\Übung\proj", r"c:\übung\proj\src\lib.rs"),
        WindowsLexicalOutcome::InsideWorkspace { ref relative_path, .. } if relative_path == "src/lib.rs"
    ));
    // NTFS 1-to-1 `$UpCase` 边界：禁止 1-to-2 展开把 `C:\İ` 与 `C:\i\u{0307}` 或 `ß` 与 `SS` 误判等价，
    // 同时归并希腊字母 `σ`/`ς` 并确保禁用路径 glob 与目录比较一致支持 Unicode 大小写折叠。
    assert!(matches!(
        validate_windows_path_lexical("C:\\\u{0130}", "C:\\i\u{0307}\\secret"),
        WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace { .. })
    ));
    assert!(matches!(
        validate_windows_path_lexical(r"C:\straße", r"C:\STRASSE\a"),
        WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace { .. })
    ));
    assert!(matches!(
        validate_windows_path_lexical("C:\\\u{03c3}rc", "C:\\\u{03c2}rc\\a.rs"),
        WindowsLexicalOutcome::InsideWorkspace { ref relative_path, .. } if relative_path == "a.rs"
    ));
    assert!(crate::path_glob_match("Übung/**", "übung/.env", true));
    assert!(!crate::path_glob_match(
        "\u{0130}/**",
        "i\u{0307}/.env",
        true
    ));

    #[cfg(windows)]
    {
        let temp = TempDir::new().expect("创建临时目录失败");
        let validator = WorkspacePathValidator::new(temp.path(), Vec::new()).expect("初始化失败");
        for bad in [
            ".env::$DATA",
            "secrets/key.pem:stream",
            ".env.",
            "secret.pem ",
            "sub./file.txt",
            "...",
        ] {
            let outcome = validator.validate(bad);
            assert!(
                matches!(
                    &outcome,
                    PathCheckOutcome::Violation(v @ PathViolation::InvalidPathSegment { .. })
                        if v.is_hard_deny()
                ),
                "Windows 运行期校验必须硬拒绝 `{bad}`，实际: {outcome:?}"
            );
        }
        assert!(
            paths_equivalent(
                Path::new(r"C:\Übung\File.txt"),
                Path::new(r"c:\übung\file.txt")
            ),
            "Windows Unicode 大小写路径应判定等价"
        );
        assert_eq!(
            snapshot_path_key(Path::new(r"C:\Übung\File.txt")),
            snapshot_path_key(Path::new(r"c:\übung\file.txt"))
        );
    }
}

#[test]
fn rootless_validation_external_dir_extraction_and_forbidden_dirs() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let ext_dir = temp.path().join("external_proj");
    fs::create_dir_all(&ext_dir).expect("创建外部目录失败");
    let ext_file = ext_dir.join("notes.txt");
    fs::write(&ext_file, "ok").expect("写入测试文件失败");

    // 无工作区模式：相对路径硬拒决；绝对路径正常解析
    assert!(matches!(
        validate_path_without_workspace("relative/file.txt"),
        Err(PathViolation::RelativeWithoutWorkspace { .. })
    ));
    let resolved_file =
        validate_path_without_workspace(&ext_file.to_string_lossy()).expect("绝对路径应通过解析");
    let resolved_missing =
        validate_path_without_workspace(&ext_dir.join("missing/sub/new.rs").to_string_lossy())
            .expect("不存在绝对尾部应回溯至已存在祖先");

    // 外部目录抽取：存在目录用自身，文件/不存在路径回溯到最深已存在祖先目录
    let canon_ext = strip_display_path(&fs::canonicalize(&ext_dir).expect("规范目录"));
    assert_eq!(
        extract_external_directory_target(&canon_ext).as_deref(),
        Some(canon_ext.as_path())
    );
    assert_eq!(
        extract_external_directory_target(&resolved_file).as_deref(),
        Some(canon_ext.as_path())
    );
    assert_eq!(
        extract_external_directory_target(&resolved_missing).as_deref(),
        Some(canon_ext.as_path())
    );

    assert!(is_path_within_directory(&resolved_file, &canon_ext));
    assert!(is_path_within_directory(&resolved_missing, &canon_ext));
    assert!(!is_path_within_directory(temp.path(), &canon_ext));

    // 禁止记住边界：盘符根、系统根、用户家目录、protectedPaths
    assert!(is_forbidden_remember_directory(Path::new("/"), &[]));
    assert!(is_forbidden_remember_directory(Path::new("/etc"), &[]));
    assert!(is_forbidden_remember_directory(
        Path::new("/etc/nginx"),
        &[]
    ));
    assert!(is_forbidden_remember_directory(Path::new("/usr"), &[]));
    assert!(is_forbidden_remember_directory(Path::new("/System"), &[]));
    #[cfg(windows)]
    {
        assert!(is_forbidden_remember_directory(Path::new(r"C:\"), &[]));
        assert!(is_forbidden_remember_directory(
            Path::new(r"C:\Windows"),
            &[]
        ));
        assert!(is_forbidden_remember_directory(
            Path::new(r"C:\Windows\System32"),
            &[]
        ));
        assert!(is_forbidden_remember_directory(
            Path::new(r"C:\Program Files"),
            &[]
        ));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        assert!(is_forbidden_remember_directory(Path::new(&home), &[]));
    }
    assert!(!is_forbidden_remember_directory(&canon_ext, &[]));
    assert!(is_forbidden_remember_directory(
        &canon_ext,
        &["**/external_proj/**".to_owned()]
    ));
}
