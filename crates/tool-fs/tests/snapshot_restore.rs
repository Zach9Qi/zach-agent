use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use agent_core::{
    CancelToken, CapturedFileChange, CoreError, FileSnapshotPreState, FileSnapshotRecorder, Tool,
    ToolCallContext, ToolProgress,
};
use serde_json::json;
use tempfile::TempDir;
use tool_fs::{
    FileEditTool, FileWriteTool, FsSandboxConfig, MAX_WRITE_BYTES, OutsidePolicy, RestoreConfig,
    RestoreFilePlan, TOOL_FILE_EDIT, TOOL_FILE_WRITE, execute_restore, preflight_restore,
};
use workspace_sandbox::snapshot_path_key;

#[derive(Default)]
struct RecordingSnapshots {
    items: Mutex<Vec<CapturedFileChange>>,
    fail_message: Mutex<Option<String>>,
}

impl RecordingSnapshots {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn take(&self) -> Vec<CapturedFileChange> {
        self.items.lock().expect("snapshots lock").clone()
    }
}

impl FileSnapshotRecorder for RecordingSnapshots {
    fn record_file_change(&self, change: CapturedFileChange) -> Result<(), CoreError> {
        if let Some(msg) = self.fail_message.lock().expect("fail lock").clone() {
            return Err(CoreError::Internal { message: msg });
        }
        self.items.lock().expect("snapshots lock").push(change);
        Ok(())
    }
}

fn make_call(tool_name: &str, arguments: serde_json::Value) -> ToolCallContext {
    ToolCallContext {
        session_id: "sess_snap".into(),
        step_index: 0,
        tool_use_id: "tu_snap".into(),
        tool_name: tool_name.into(),
        arguments,
    }
}

fn create_dir_link_or_junction(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|out| out.status.success())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

#[tokio::test]
async fn write_and_edit_capture_absent_non_utf8_bytes_oversized_and_created_parents() {
    let temp = TempDir::new().expect("创建临时工作区失败");
    let workspace = temp.path();
    fs::create_dir_all(workspace.join("existing_dir")).expect("建已有目录失败");

    let recorder = RecordingSnapshots::new();
    let cfg = FsSandboxConfig::new(workspace)
        .with_snapshot_recorder(Arc::clone(&recorder) as Arc<dyn FileSnapshotRecorder>);
    let writer = FileWriteTool::new(cfg.clone()).expect("初始化 file_write 失败");
    let editor = FileEditTool::new(cfg).expect("初始化 file_edit 失败");

    // 1. 新建嵌套文件：仅记录本次新建的 a 与 a/b，不计入原本存在的 existing_dir
    let out_new = writer
        .execute(
            make_call(
                TOOL_FILE_WRITE,
                json!({ "path": "existing_dir/a/b/new.txt", "content": "hello" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("file_write 不应报 CoreError");
    assert!(!out_new.is_error);

    // 2. 覆写原为非 UTF-8 二进制内容的文件：无损捕获原字节
    let bin_path = workspace.join("raw.bin");
    let raw_bytes = vec![0u8, 0xFF, 0xFE, b'\r', b'\n', b'A'];
    fs::write(&bin_path, &raw_bytes).expect("写原始二进制失败");
    let out_bin = writer
        .execute(
            make_call(
                TOOL_FILE_WRITE,
                json!({ "path": "raw.bin", "content": "replaced" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("覆写二进制不应报 CoreError");
    assert!(!out_bin.is_error);

    // 3. 覆写超过 2 MiB 的既有文件：捕获 Oversized 而非读爆内存
    let huge_len = MAX_WRITE_BYTES + 128;
    fs::write(workspace.join("huge.txt"), vec![b'z'; huge_len]).expect("写大文件失败");
    let out_huge = writer
        .execute(
            make_call(
                TOOL_FILE_WRITE,
                json!({ "path": "huge.txt", "content": "small" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("覆写大文件不应报 CoreError");
    assert!(!out_huge.is_error);

    // 4. file_edit 未命中不产生快照，命中时零额外 I/O 捕获原字节
    fs::write(workspace.join("note.txt"), "alpha\nbeta\n").expect("写 note 失败");
    let out_miss = editor
        .execute(
            make_call(
                TOOL_FILE_EDIT,
                json!({ "path": "note.txt", "old_string": "missing", "new_string": "x" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("未命中应返回业务错");
    assert!(out_miss.is_error);

    let out_hit = editor
        .execute(
            make_call(
                TOOL_FILE_EDIT,
                json!({ "path": "note.txt", "old_string": "beta", "new_string": "gamma" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("命中编辑不应报 CoreError");
    assert!(!out_hit.is_error);

    let recorded = recorder.take();
    assert_eq!(recorded.len(), 4, "失败编辑不应产生快照");

    assert_eq!(recorded[0].pre_state, FileSnapshotPreState::Absent);
    assert_eq!(
        recorded[0].relative_path.as_deref(),
        Some("existing_dir/a/b/new.txt")
    );
    assert_eq!(recorded[0].created_parents.len(), 2);
    assert!(recorded[0].created_parents[0].ends_with("a"));
    assert!(recorded[0].created_parents[1].ends_with("b"));

    assert_eq!(
        recorded[1].pre_state,
        FileSnapshotPreState::Bytes(raw_bytes)
    );
    assert_eq!(
        recorded[2].pre_state,
        FileSnapshotPreState::Oversized {
            byte_len: huge_len as u64,
        }
    );
    assert_eq!(
        recorded[3].pre_state,
        FileSnapshotPreState::Bytes(b"alpha\nbeta\n".to_vec())
    );

    // 5. recorder 报错必须向上传播为 CoreError，不得静默吞错
    *recorder.fail_message.lock().expect("fail lock") = Some("recorder failed".into());
    let err = writer
        .execute(
            make_call(
                TOOL_FILE_WRITE,
                json!({ "path": "err.txt", "content": "x" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect_err("recorder 失败必须返回 CoreError");
    assert!(err.to_string().contains("recorder failed"));
}

#[tokio::test]
async fn restore_restores_bytes_deletes_absent_cleans_only_empty_created_parents_and_skips_oversized()
 {
    let temp = TempDir::new().expect("创建临时工作区失败");
    let workspace = temp.path();
    let ws_canon = fs::canonicalize(workspace).expect("规范化工作区失败");

    // 预先存在空目录 keep_empty，以及待覆写的二进制与大文件
    fs::create_dir_all(ws_canon.join("keep_empty")).expect("建 keep_empty 失败");
    let bin_orig = vec![0u8, 0x80, 0xFF, b'\n'];
    fs::write(ws_canon.join("data.bin"), &bin_orig).expect("写 data.bin 失败");
    let huge_len = MAX_WRITE_BYTES + 64;
    fs::write(ws_canon.join("big.dat"), vec![b'H'; huge_len]).expect("写 big.dat 失败");

    let recorder = RecordingSnapshots::new();
    let writer = FileWriteTool::new(
        FsSandboxConfig::new(&ws_canon)
            .with_snapshot_recorder(Arc::clone(&recorder) as Arc<dyn FileSnapshotRecorder>),
    )
    .expect("初始化 file_write 失败");

    for (path, content) in [
        ("data.bin", "mutated"),
        ("big.dat", "shrunk"),
        ("new_tree/deep/auto.txt", "created"),
        ("shared_tree/sub/one.txt", "one"),
    ] {
        let out = writer
            .execute(
                make_call(TOOL_FILE_WRITE, json!({ "path": path, "content": content })),
                CancelToken::default(),
                ToolProgress::noop(),
            )
            .await
            .expect("写入失败");
        assert!(!out.is_error);
    }

    // 用户手动在 shared_tree 放了一个自己的文件，回退不得误删 shared_tree 及其手动文件
    fs::write(ws_canon.join("shared_tree/manual.txt"), "user data").expect("写手动文件失败");

    let captured = recorder.take();
    let plans: Vec<RestoreFilePlan> = captured
        .iter()
        .map(|c| RestoreFilePlan {
            canonical_path: c.canonical_path.clone(),
            relative_path: c.relative_path.clone(),
            inside_workspace: c.inside_workspace,
            path_key: c.path_key.clone(),
            pre_state: c.pre_state.clone(),
        })
        .collect();
    let created_parents: Vec<String> = captured
        .iter()
        .flat_map(|c| c.created_parents.iter().cloned())
        .collect();

    let summary = execute_restore(&RestoreConfig::new(&ws_canon), &plans, &created_parents)
        .expect("执行还原应成功");
    assert_eq!(summary.restored_files, 1);
    assert_eq!(summary.deleted_files, 2);
    assert_eq!(summary.skipped_unrestorable, 1);

    assert_eq!(
        fs::read(ws_canon.join("data.bin")).expect("读回 data.bin"),
        bin_orig
    );
    assert_eq!(
        fs::read_to_string(ws_canon.join("big.dat")).expect("读回 big.dat"),
        "shrunk",
        "Oversized 条目必须跳过不改盘"
    );
    assert!(
        !ws_canon.join("new_tree").exists(),
        "变空的新建父目录树应被由深到浅删净"
    );
    assert!(
        !ws_canon.join("shared_tree/sub").exists(),
        "变空的子目录 sub 应删除"
    );
    assert_eq!(
        fs::read_to_string(ws_canon.join("shared_tree/manual.txt")).expect("读手动文件"),
        "user data",
        "非空目录与用户手动文件绝不得删除"
    );
    assert!(
        ws_canon.join("keep_empty").exists(),
        "原本存在的空目录不得误删"
    );
}

#[tokio::test]
async fn restore_handles_manually_deleted_parents_for_absent_and_inside_or_outside_bytes() {
    let base = TempDir::new().expect("创建临时根目录失败");
    let workspace = base.path().join("ws");
    let outside = base.path().join("outside");
    fs::create_dir_all(workspace.join("nested")).expect("建工作区子目录失败");
    fs::create_dir_all(outside.join("ext_sub")).expect("建区外子目录失败");

    let ws_canon = fs::canonicalize(&workspace).expect("规范化 ws 失败");
    let outside_canon = fs::canonicalize(&outside).expect("规范化 outside 失败");

    let inside_existing = ws_canon.join("nested/in.txt");
    let outside_existing = outside_canon.join("ext_sub/out.txt");
    fs::write(&inside_existing, "orig-in").expect("写区内文件失败");
    fs::write(&outside_existing, "orig-out").expect("写区外文件失败");

    let recorder = RecordingSnapshots::new();
    let writer = FileWriteTool::new(
        FsSandboxConfig::new(&ws_canon)
            .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate)
            .with_snapshot_recorder(Arc::clone(&recorder) as Arc<dyn FileSnapshotRecorder>),
    )
    .expect("初始化 file_write 失败");

    for (path, content) in [
        ("nested/in.txt".to_owned(), "changed-in"),
        (
            outside_existing.to_string_lossy().into_owned(),
            "changed-out",
        ),
        ("vanished/dir/new.txt".to_owned(), "new-file"),
    ] {
        let out = writer
            .execute(
                make_call(TOOL_FILE_WRITE, json!({ "path": path, "content": content })),
                CancelToken::default(),
                ToolProgress::noop(),
            )
            .await
            .expect("写入失败");
        assert!(!out.is_error, "写入 `{path}` 应成功: {out:?}");
    }

    // 模拟用户在回退前手动删掉了全部三个父目录
    fs::remove_dir_all(ws_canon.join("nested")).expect("手删 nested 失败");
    fs::remove_dir_all(outside_canon.join("ext_sub")).expect("手删 ext_sub 失败");
    fs::remove_dir_all(ws_canon.join("vanished")).expect("手删 vanished 失败");

    let captured = recorder.take();
    let plans: Vec<RestoreFilePlan> = captured
        .iter()
        .map(|c| RestoreFilePlan {
            canonical_path: c.canonical_path.clone(),
            relative_path: c.relative_path.clone(),
            inside_workspace: c.inside_workspace,
            path_key: c.path_key.clone(),
            pre_state: c.pre_state.clone(),
        })
        .collect();
    let created_parents: Vec<String> = captured
        .iter()
        .flat_map(|c| c.created_parents.iter().cloned())
        .collect();

    let cfg = RestoreConfig::new(&ws_canon);
    preflight_restore(&cfg, &plans).expect("父目录手删后预检应兼容通过");
    let summary = execute_restore(&cfg, &plans, &created_parents).expect("执行还原应成功");
    assert_eq!(summary.restored_files, 2);
    assert_eq!(summary.deleted_files, 0, "已手删的 Absent 文件应幂等跳过");

    assert_eq!(
        fs::read_to_string(&inside_existing).expect("读回区内文件"),
        "orig-in"
    );
    assert_eq!(
        fs::read_to_string(&outside_existing).expect("读回区外文件"),
        "orig-out"
    );
    assert!(!ws_canon.join("vanished").exists());
}

#[test]
fn restore_preflight_blocks_denied_patterns_directory_target_and_reparse_links() {
    let base = TempDir::new().expect("创建临时目录失败");
    let workspace = base.path().join("ws");
    let outside = base.path().join("outside");
    let decoy = base.path().join("decoy");
    fs::create_dir_all(workspace.join("sub")).expect("建 ws/sub 失败");
    fs::create_dir_all(outside.join("dir")).expect("建 outside/dir 失败");
    fs::create_dir_all(&decoy).expect("建 decoy 失败");

    let ws_canon = fs::canonicalize(&workspace).expect("规范化 ws 失败");
    let outside_canon = fs::canonicalize(&outside).expect("规范化 outside 失败");
    let decoy_canon = fs::canonicalize(&decoy).expect("规范化 decoy 失败");

    // 1. 命中当前 denied_path_patterns 拒绝且零修改
    let secret_file = ws_canon.join(".env");
    fs::write(&secret_file, "MODIFIED=1").expect("写 .env 失败");
    let denied_plan = RestoreFilePlan {
        canonical_path: workspace_sandbox::strip_display_path(&secret_file)
            .to_string_lossy()
            .into_owned(),
        relative_path: Some(".env".into()),
        inside_workspace: true,
        path_key: snapshot_path_key(&secret_file),
        pre_state: FileSnapshotPreState::Bytes(b"ORIGINAL=1".to_vec()),
    };
    let denied_cfg = RestoreConfig::new(&ws_canon).with_denied_path_patterns(["**/.env"]);
    assert!(preflight_restore(&denied_cfg, std::slice::from_ref(&denied_plan)).is_err());
    assert!(execute_restore(&denied_cfg, &[denied_plan], &[]).is_err());
    assert_eq!(
        fs::read_to_string(&secret_file).expect("读 .env"),
        "MODIFIED=1"
    );

    // 2. 目标被替换为目录时预检拦截且零修改
    let became_dir = ws_canon.join("became_dir");
    fs::create_dir_all(&became_dir).expect("建目录失败");
    let dir_plan = RestoreFilePlan {
        canonical_path: workspace_sandbox::strip_display_path(&became_dir)
            .to_string_lossy()
            .into_owned(),
        relative_path: Some("became_dir".into()),
        inside_workspace: true,
        path_key: snapshot_path_key(&became_dir),
        pre_state: FileSnapshotPreState::Bytes(b"file".to_vec()),
    };
    assert!(preflight_restore(&RestoreConfig::new(&ws_canon), &[dir_plan]).is_err());

    // 3. 区外祖先被替换为目录联接/符号链接时预检必须拦截；created_parents 含目录联接时清理必须跳过不误删
    let outside_dir = outside_canon.join("dir");
    let outside_target = outside_dir.join("victim.txt");
    let outside_plan = RestoreFilePlan {
        canonical_path: workspace_sandbox::strip_display_path(&outside_target)
            .to_string_lossy()
            .into_owned(),
        relative_path: None,
        inside_workspace: false,
        path_key: snapshot_path_key(&outside_target),
        pre_state: FileSnapshotPreState::Bytes(b"orig".to_vec()),
    };
    fs::remove_dir_all(&outside_dir).expect("删除原 dir 失败");
    if create_dir_link_or_junction(&outside_dir, &decoy_canon) {
        let err = preflight_restore(&RestoreConfig::new(&ws_canon), &[outside_plan])
            .expect_err("区外祖先变更为目录联接/符号链接必须被拦截");
        assert!(
            err.contains("符号链接") || err.contains("目录联接"),
            "报错应明确提示重解析点拦截: {err}"
        );

        // created_parents 中的目录联接绝不可被 remove_dir 删掉
        let junction_parent = ws_canon.join("sub/link_parent");
        if create_dir_link_or_junction(&junction_parent, &decoy_canon) {
            let dummy_file = ws_canon.join("sub/ok.txt");
            fs::write(&dummy_file, "tmp").expect("写 ok.txt 失败");
            let ok_plan = RestoreFilePlan {
                canonical_path: workspace_sandbox::strip_display_path(&dummy_file)
                    .to_string_lossy()
                    .into_owned(),
                relative_path: Some("sub/ok.txt".into()),
                inside_workspace: true,
                path_key: snapshot_path_key(&dummy_file),
                pre_state: FileSnapshotPreState::Absent,
            };
            let link_str = workspace_sandbox::strip_display_path(&junction_parent)
                .to_string_lossy()
                .into_owned();
            execute_restore(&RestoreConfig::new(&ws_canon), &[ok_plan], &[link_str])
                .expect("清理阶段跳过目录联接不应报错");
            assert!(
                fs::symlink_metadata(&junction_parent).is_ok(),
                "目录联接本身绝不可被 remove_dir 误删"
            );
            // 清理临时目录联接
            let _ = fs::remove_dir(&junction_parent);
            let _ = PathBuf::from(&decoy_canon);
        }
        let _ = fs::remove_dir(&outside_dir);
    }
}

#[tokio::test]
async fn restore_supports_extra_allowed_roots_and_unnormalized_workspace_config() {
    let base = TempDir::new().expect("创建临时根目录失败");
    let workspace = base.path().join("ws");
    let extra = base.path().join("shared_extra");
    fs::create_dir_all(&workspace).expect("建工作区失败");
    fs::create_dir_all(&extra).expect("建额外允许根目录失败");

    let ws_canon = fs::canonicalize(&workspace).expect("规范化 ws 失败");
    let extra_canon = fs::canonicalize(&extra).expect("规范化 extra 失败");
    let extra_file = extra_canon.join("notes.txt");
    fs::write(&extra_file, "original-extra").expect("写 extra 文件失败");

    let recorder = RecordingSnapshots::new();
    let writer = FileWriteTool::new(
        FsSandboxConfig::new(&ws_canon)
            .with_extra_allowed_root(&extra_canon)
            .with_snapshot_recorder(Arc::clone(&recorder) as Arc<dyn FileSnapshotRecorder>),
    )
    .expect("初始化 file_write 失败");

    let out = writer
        .execute(
            make_call(
                TOOL_FILE_WRITE,
                json!({ "path": extra_file.to_string_lossy(), "content": "changed-extra" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("写入 extra 文件失败");
    assert!(!out.is_error, "extra 根内写入应成功: {out:?}");

    let captured = recorder.take();
    assert_eq!(captured.len(), 1);
    assert!(
        captured[0].inside_workspace,
        "extra_allowed_roots 内应标记为 inside_workspace"
    );

    let plan = RestoreFilePlan {
        canonical_path: captured[0].canonical_path.clone(),
        relative_path: captured[0].relative_path.clone(),
        inside_workspace: captured[0].inside_workspace,
        path_key: captured[0].path_key.clone(),
        pre_state: captured[0].pre_state.clone(),
    };

    // 刻意传入未规范工作区路径（含 `.` 分量）并挂载 extra_allowed_roots，验证 Windows 词法校验不误拒
    let unnormalized_ws = workspace.join(".");
    let restore_cfg =
        RestoreConfig::new(&unnormalized_ws).with_extra_allowed_roots([extra_canon.clone()]);
    preflight_restore(&restore_cfg, std::slice::from_ref(&plan))
        .expect("extra_allowed_roots 与未规范工作区预检应通过");
    let summary = execute_restore(&restore_cfg, &[plan], &[]).expect("extra 根内文件还原应成功");
    assert_eq!(summary.restored_files, 1);
    assert_eq!(
        fs::read_to_string(&extra_file).expect("读回 extra 文件失败"),
        "original-extra"
    );
}

#[test]
fn cleanup_created_parents_skips_directories_behind_ancestor_symlink_or_junction() {
    let base = TempDir::new().expect("创建临时目录失败");
    let workspace = base.path().join("ws");
    let decoy = base.path().join("decoy");
    let decoy_deep = decoy.join("deep");
    fs::create_dir_all(&workspace).expect("建工作区失败");
    fs::create_dir_all(&decoy_deep).expect("建 decoy/deep 空目录失败");

    let ws_canon = fs::canonicalize(&workspace).expect("规范化 ws 失败");
    let decoy_canon = fs::canonicalize(&decoy).expect("规范化 decoy 失败");
    let decoy_deep_canon = decoy_canon.join("deep");

    // 构造中间祖先链接：ws/sub -> decoy，并传入 created_parents = ["ws/sub/deep"]
    let ancestor_link = ws_canon.join("sub");
    if !create_dir_link_or_junction(&ancestor_link, &decoy_canon) {
        return;
    }

    let dummy = ws_canon.join("keep.txt");
    fs::write(&dummy, "tmp").expect("写 keep.txt 失败");
    let ok_plan = RestoreFilePlan {
        canonical_path: workspace_sandbox::strip_display_path(&dummy)
            .to_string_lossy()
            .into_owned(),
        relative_path: Some("keep.txt".into()),
        inside_workspace: true,
        path_key: snapshot_path_key(&dummy),
        pre_state: FileSnapshotPreState::Absent,
    };

    let trapped_parent = workspace_sandbox::strip_display_path(&ancestor_link.join("deep"))
        .to_string_lossy()
        .into_owned();
    execute_restore(
        &RestoreConfig::new(&ws_canon),
        &[ok_plan],
        &[trapped_parent],
    )
    .expect("清理阶段应安全跳过祖先为链接的目录而不报错");

    assert!(
        decoy_deep_canon.exists(),
        "cleanup_created_parents 绝不得穿透中间符号链接/目录联接删掉外部 decoy/deep 空目录"
    );
    let _ = fs::remove_dir(&ancestor_link);
}
