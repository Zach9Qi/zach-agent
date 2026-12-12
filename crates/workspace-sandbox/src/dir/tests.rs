#![cfg(test)]

use std::fs;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;

use tempfile::TempDir;

use super::{ensure_safe_dir_chain_with_anchor, ensure_safe_directory, is_symlink_or_reparse_link};
use crate::path::{paths_equivalent, strip_display_path};

fn create_dir_link(link_path: &Path, target: &Path) {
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
                let status = Command::new("cmd")
                    .args([
                        "/C",
                        "mklink",
                        "/J",
                        &link_path.to_string_lossy(),
                        &target.to_string_lossy(),
                    ])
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

fn create_dangling_dir_link(link_path: &Path, scratch_parent: &Path) {
    #[cfg(unix)]
    {
        let nonexistent = scratch_parent.join("never_existed_dir_target");
        std::os::unix::fs::symlink(&nonexistent, link_path).expect("Unix 创建悬空符号链接应成功");
    }
    #[cfg(windows)]
    {
        let transient = scratch_parent.join("transient_dir_junction_target");
        fs::create_dir_all(&transient).expect("创建临时联接目标失败");
        create_dir_link(link_path, &transient);
        fs::remove_dir(&transient).expect("删除临时联接目标失败");
    }
}

#[test]
fn is_symlink_or_reparse_link_classifies_real_entries_links_and_dangling_links() {
    let base = TempDir::new().expect("创建临时根失败");
    let real_dir = base.path().join("real_dir");
    let real_file = base.path().join("real.txt");
    let outside = base.path().join("outside");
    let scratch = base.path().join("scratch");
    fs::create_dir_all(&real_dir).expect("创建 real_dir 失败");
    fs::create_dir_all(&outside).expect("创建 outside 失败");
    fs::create_dir_all(&scratch).expect("创建 scratch 失败");
    fs::write(&real_file, "ok").expect("写入 real.txt 失败");

    let link_dir = base.path().join("link_dir");
    create_dir_link(&link_dir, &outside);
    let dangling = base.path().join("dangling");
    create_dangling_dir_link(&dangling, &scratch);

    assert!(!is_symlink_or_reparse_link(
        &real_dir,
        &fs::symlink_metadata(&real_dir).expect("读 real_dir 元数据")
    ));
    assert!(!is_symlink_or_reparse_link(
        &real_file,
        &fs::symlink_metadata(&real_file).expect("读 real_file 元数据")
    ));
    assert!(is_symlink_or_reparse_link(
        &link_dir,
        &fs::symlink_metadata(&link_dir).expect("读 link_dir 元数据")
    ));
    assert!(is_symlink_or_reparse_link(
        &dangling,
        &fs::symlink_metadata(&dangling).expect("读 dangling 元数据")
    ));
}

#[test]
fn ensure_safe_directory_creates_nested_dirs_and_is_idempotent() {
    let base = TempDir::new().expect("创建临时根失败");
    let target = base.path().join("level1").join("level2").join("level3");

    let created = ensure_safe_directory(&target).expect("真实多级目录应安全创建成功");
    assert!(created.is_dir(), "目录应存在: {}", created.display());
    assert!(
        !created.to_string_lossy().starts_with(r"\\?\"),
        "返回展示路径不应保留 Windows 逐字前缀: {}",
        created.display()
    );

    // 重复调用幂等，且兼容尾随分隔符与 `.` 分量
    let repeated = ensure_safe_directory(&target.join(".")).expect("重复调用应幂等成功");
    assert!(paths_equivalent(&created, &repeated));

    let with_trailing = PathBuf::from(format!(
        "{}{}",
        created.display(),
        std::path::MAIN_SEPARATOR
    ));
    let trailing_ok = ensure_safe_directory(&with_trailing).expect("尾随分隔符路径应成功");
    assert!(paths_equivalent(&created, &trailing_ok));
}

#[test]
fn ensure_safe_directory_blocks_leaf_intermediate_and_dangling_links_without_side_effects() {
    let base = TempDir::new().expect("创建临时根失败");
    let root = base.path().join("root");
    let outside = base.path().join("outside");
    let outside_existing = outside.join("existing");
    let scratch = base.path().join("scratch");
    fs::create_dir_all(&root).expect("创建 root 失败");
    fs::create_dir_all(&outside_existing).expect("创建 outside/existing 失败");
    fs::create_dir_all(&scratch).expect("创建 scratch 失败");

    let regular_file = root.join("not_a_dir.txt");
    fs::write(&regular_file, "file").expect("写普通文件失败");

    let link_out = root.join("link_out");
    create_dir_link(&link_out, &outside);
    let dangling = root.join("dangling");
    create_dangling_dir_link(&dangling, &scratch);

    for bad in [
        link_out.clone(),
        link_out.join("new_sub").join("leaf"),
        link_out.join("existing"),
        link_out.join("existing").join("child"),
        dangling.clone(),
        dangling.join("sub"),
        regular_file.clone(),
        regular_file.join("sub"),
    ] {
        assert!(
            ensure_safe_directory(&bad).is_err(),
            "必须拒绝非法或含链接祖先的目录路径: {}",
            bad.display()
        );
    }

    assert!(!outside.join("new_sub").exists());
    assert!(!outside_existing.join("child").exists());
}

#[test]
fn ensure_safe_directory_rejects_invalid_and_relative_paths() {
    let base = TempDir::new().expect("创建临时根失败");
    let parent_traversal = base.path().join("a").join("..").join("b");

    for bad in [
        Path::new(""),
        Path::new("   "),
        Path::new("relative/dir"),
        Path::new("sub\0evil"),
        Path::new(r"\\server\share\dir"),
        Path::new(r"\\.\PhysicalDrive0"),
        parent_traversal.as_path(),
    ] {
        assert!(
            ensure_safe_directory(bad).is_err(),
            "必须拒绝非法目录路径: {}",
            bad.display()
        );
    }
}

#[test]
fn ensure_safe_dir_chain_with_anchor_records_created_dirs_and_enforces_anchor_check() {
    let base = TempDir::new().expect("创建临时根失败");
    let canon_root = strip_display_path(&fs::canonicalize(base.path()).expect("规范化根失败"));
    let existing = canon_root.join("existing");
    fs::create_dir_all(&existing).expect("创建 existing 失败");

    // 1. 锚点回调拒绝时零磁盘副作用
    let rejected_target = existing.join("should_not_exist").join("deep");
    let err = ensure_safe_dir_chain_with_anchor(&rejected_target, |anchor| {
        assert!(paths_equivalent(anchor, &existing));
        Err("anchor denied".to_owned())
    })
    .expect_err("锚点回调拒绝时必须返回错误");
    assert_eq!(err, "anchor denied");
    assert!(!existing.join("should_not_exist").exists());

    // 2. 锚点放行时仅记录本次新建目录（由浅到深，不含已存在目录）
    let target = existing.join("a").join("b").join("c");
    let mut seen_anchor = None;
    let outcome = ensure_safe_dir_chain_with_anchor(&target, |anchor| {
        seen_anchor = Some(anchor.to_path_buf());
        Ok(())
    })
    .expect("合法多级目录应创建成功");
    assert!(paths_equivalent(
        seen_anchor.as_deref().expect("应调用锚点回调"),
        &existing
    ));
    assert!(paths_equivalent(&outcome.canonical_dir, &target));
    assert_eq!(outcome.created_dirs.len(), 3);
    assert!(paths_equivalent(
        Path::new(&outcome.created_dirs[0]),
        &existing.join("a")
    ));
    assert!(paths_equivalent(
        Path::new(&outcome.created_dirs[1]),
        &existing.join("a").join("b")
    ));
    assert!(paths_equivalent(
        Path::new(&outcome.created_dirs[2]),
        &target
    ));

    // 3. 再次调用全部已存在，created_dirs 必须为空
    let second = ensure_safe_dir_chain_with_anchor(&target, |_| Ok(())).expect("二次调用应成功");
    assert!(second.created_dirs.is_empty());
}

#[test]
fn ensure_safe_dir_chain_with_anchor_rejects_symlink_and_ancestor_drift() {
    let base = TempDir::new().expect("创建临时根失败");
    let canon_base = strip_display_path(&fs::canonicalize(base.path()).expect("规范化根失败"));
    let workspace = canon_base.join("ws");
    let outside = canon_base.join("outside");
    let outside_sub = outside.join("sub");
    fs::create_dir_all(&workspace).expect("创建 ws 失败");
    fs::create_dir_all(&outside_sub).expect("创建 outside/sub 失败");

    let link_out = workspace.join("link_out");
    create_dir_link(&link_out, &outside);

    // 尾部不存在：最深已存在祖先直接命中链接
    assert!(
        ensure_safe_dir_chain_with_anchor(&link_out.join("new_dir").join("leaf"), |_| Ok(()))
            .is_err()
    );
    // 中间链接指向的区外已有子目录：规范路径与逻辑路径漂移被拦截
    assert!(
        ensure_safe_dir_chain_with_anchor(&link_out.join("sub").join("child"), |_| Ok(())).is_err()
    );
    assert!(!outside.join("new_dir").exists());
    assert!(!outside_sub.join("child").exists());
}

#[cfg(windows)]
#[test]
fn ensure_safe_directory_handles_windows_verbatim_and_case_variations() {
    let base = TempDir::new().expect("创建临时根失败");
    let canon = fs::canonicalize(base.path()).expect("规范化临时根失败");
    let verbatim_target = canon.join("verbatim_dir").join("nested");
    let created = ensure_safe_directory(&verbatim_target).expect("Windows 逐字前缀路径应支持");
    assert!(created.is_dir());

    let lowered = created
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let again = ensure_safe_directory(Path::new(&lowered)).expect("大小写与正斜杠变体应支持");
    assert!(paths_equivalent(&created, &again));
}
