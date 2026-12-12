#![cfg(test)]

use std::fs;
use std::path::Path;

use agent_core::{CancelToken, Tool, ToolCallContext, ToolProgress};
use serde_json::json;
use tempfile::TempDir;

use super::write_file_atomic;
use crate::{EditTool, FsSandboxConfig, TOOL_EDIT, TOOL_WRITE, WriteTool};

fn list_entry_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("读取目录失败")
        .map(|entry| {
            entry
                .expect("读取目录项失败")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn write_file_atomic_creates_and_overwrites_without_leaving_temp_files() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let target = temp.path().join("data.txt");

    // 1. 新建文件
    write_file_atomic(&target, b"initial content\n").expect("新建文件原子写应成功");
    assert_eq!(
        fs::read(&target).expect("读回新建文件失败"),
        b"initial content\n"
    );
    assert_eq!(list_entry_names(temp.path()), vec!["data.txt"]);

    // 2. 覆写已有文件（更短内容，验证完整替换无尾字节残留）
    write_file_atomic(&target, b"short").expect("短内容覆写应成功");
    assert_eq!(fs::read(&target).expect("读回短内容失败"), b"short");
    assert_eq!(list_entry_names(temp.path()), vec!["data.txt"]);

    // 3. 覆写为空内容
    write_file_atomic(&target, b"").expect("空内容覆写应成功");
    assert_eq!(fs::read(&target).expect("读回空文件失败"), b"");
    assert_eq!(list_entry_names(temp.path()), vec!["data.txt"]);
}

#[test]
fn write_file_atomic_cleans_up_temp_file_when_rename_fails_on_directory_target() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let target_dir = temp.path().join("conflict_target");
    fs::create_dir(&target_dir).expect("创建同名目录失败");
    let sentinel = target_dir.join("keep.txt");
    fs::write(&sentinel, "do-not-touch").expect("写入目录哨兵文件失败");

    let err =
        write_file_atomic(&target_dir, b"new-bytes").expect_err("目标为同名目录时 rename 必须失败");
    assert!(err.contains("原子替换"), "错误信息应反映替换失败: {err}");

    // 原目录及内容保持完好，且父目录不残留任何 .zach-write.tmp.* 临时文件
    assert!(target_dir.is_dir());
    assert_eq!(
        fs::read_to_string(&sentinel).expect("哨兵文件应完好"),
        "do-not-touch"
    );
    assert_eq!(list_entry_names(temp.path()), vec!["conflict_target"]);
}

#[test]
fn write_file_atomic_rejects_missing_or_nonexistent_parent() {
    assert!(write_file_atomic(Path::new(""), b"x").is_err());
    assert!(write_file_atomic(Path::new("bare_name.txt"), b"x").is_err());

    let temp = TempDir::new().expect("创建临时目录失败");
    let missing_parent_target = temp.path().join("no_such_dir").join("file.txt");
    assert!(write_file_atomic(&missing_parent_target, b"x").is_err());
    assert!(list_entry_names(temp.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn write_file_atomic_preserves_existing_unix_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDir::new().expect("创建临时目录失败");
    let target = temp.path().join("script.sh");
    fs::write(&target, "#!/bin/sh\necho old\n").expect("写初始脚本失败");

    for mode in [0o600u32, 0o755u32, 0o640u32] {
        fs::set_permissions(&target, fs::Permissions::from_mode(mode)).expect("设置权限失败");
        write_file_atomic(&target, b"#!/bin/sh\necho new\n").expect("原子覆写应成功");
        let actual_mode = fs::metadata(&target)
            .expect("读取元数据失败")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(actual_mode, mode, "原子覆写后必须保留原权限位 {mode:#o}");
    }
    assert_eq!(list_entry_names(temp.path()), vec!["script.sh"]);
}

#[cfg(windows)]
#[test]
fn write_file_atomic_preserves_readonly_target_and_cleans_temp_on_failure() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let target = temp.path().join("readonly.txt");
    fs::write(&target, "original-protected").expect("写初始只读文件失败");

    let orig_perms = fs::metadata(&target).expect("读元数据失败").permissions();
    let mut ro_perms = orig_perms.clone();
    ro_perms.set_readonly(true);
    fs::set_permissions(&target, ro_perms).expect("设置只读属性失败");

    let res = write_file_atomic(&target, b"overwritten");
    // 恢复原始可写权限便于 TempDir 退出清理
    fs::set_permissions(&target, orig_perms).expect("恢复可写属性失败");

    assert!(res.is_err(), "Windows 只读目标文件替换应失败");
    assert_eq!(
        fs::read_to_string(&target).expect("读回原文件失败"),
        "original-protected",
        "失败时原只读文件内容绝不能被截断或破坏"
    );
    assert_eq!(list_entry_names(temp.path()), vec!["readonly.txt"]);
}

#[tokio::test]
async fn write_and_edit_tools_replace_atomically_without_residual_temp_files() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let cfg = FsSandboxConfig::new(temp.path());
    let writer = WriteTool::new(cfg.clone()).expect("初始化 WriteTool 失败");
    let editor = EditTool::new(cfg).expect("初始化 EditTool 失败");

    let make_call = |name: &str, args| ToolCallContext {
        session_id: "sess_atomic".to_owned(),
        step_index: 0,
        tool_use_id: "call_atomic".to_owned(),
        tool_name: name.to_owned(),
        arguments: args,
    };

    let created = writer
        .execute(
            make_call(
                TOOL_WRITE,
                json!({ "path": "notes.txt", "content": "alpha\nbeta\n" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("write 不应 CoreError");
    assert!(!created.is_error);
    assert_eq!(list_entry_names(temp.path()), vec!["notes.txt"]);

    let edited = editor
        .execute(
            make_call(
                TOOL_EDIT,
                json!({
                    "path": "notes.txt",
                    "edits": [{ "old": "beta", "new": "gamma" }]
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("edit 不应 CoreError");
    assert!(!edited.is_error);
    assert_eq!(
        fs::read_to_string(temp.path().join("notes.txt")).expect("读回失败"),
        "alpha\ngamma\n"
    );
    assert_eq!(list_entry_names(temp.path()), vec!["notes.txt"]);

    let overwritten = writer
        .execute(
            make_call(
                TOOL_WRITE,
                json!({ "path": "notes.txt", "content": "final\n" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("write 覆写不应 CoreError");
    assert!(!overwritten.is_error);
    assert_eq!(
        fs::read_to_string(temp.path().join("notes.txt")).expect("读回失败"),
        "final\n"
    );
    assert_eq!(list_entry_names(temp.path()), vec!["notes.txt"]);
}
