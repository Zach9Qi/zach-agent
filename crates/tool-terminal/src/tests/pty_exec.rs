#![cfg(test)]

use std::fs;
use std::path::Path;
#[cfg(windows)]
use std::process::Command;
use std::sync::{Arc, Mutex};

use agent_core::{ToolOutputChannel, ToolOutputDelta, ToolProgress};
use serde_json::json;
use tempfile::TempDir;
use terminal_pty::{DEFAULT_READ_LINES, MAX_READ_LINES};
use tokio::sync::mpsc;

use super::{spawn_delta_forwarder, write_spill_log_safely};
use crate::aux_tools::{TerminalsAction, parse_terminals_args};
use crate::output::MAX_STREAM_CAPTURE_BYTES;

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
        let nonexistent = scratch_parent.join("never_existed_spill_target");
        std::os::unix::fs::symlink(&nonexistent, link_path).expect("Unix 创建悬空符号链接应成功");
    }
    #[cfg(windows)]
    {
        let transient = scratch_parent.join("transient_spill_junction_target");
        fs::create_dir_all(&transient).expect("创建临时联接目标失败");
        create_dir_link(link_path, &transient);
        fs::remove_dir(&transient).expect("删除临时联接目标失败");
    }
}

#[tokio::test]
async fn delta_forwarder_preserves_safe_sgr_and_latches_capture_cap() {
    let recorded: Arc<Mutex<Vec<ToolOutputDelta>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&recorded);
    let progress = ToolProgress::from_fn(move |delta| {
        sink.lock().expect("delta lock").push(delta);
    });

    let (tx, rx) = mpsc::channel(16);
    let handle = spawn_delta_forwarder(rx, progress);

    tx.send("\x1b[32mok\x1b[0m\n".to_owned()).await.unwrap();
    tx.send("x".repeat(MAX_STREAM_CAPTURE_BYTES - 12))
        .await
        .unwrap();
    // 剩余 1 字节时发入带 SGR 与中文的块，必须完整锁死上限并立即关闭接收端，后续块不再发出。
    let _ = tx.send("\x1b[31m中\x1b[0m".to_owned()).await;
    let _ = tx.send("after-cap".to_owned()).await;
    drop(tx);
    handle.await.expect("转发任务应正常退出");

    let list = recorded.lock().expect("delta lock").clone();
    assert!(list.iter().all(|d| d.channel == ToolOutputChannel::Stdout));
    let merged: String = list.into_iter().map(|d| d.text).collect();
    assert!(merged.starts_with("\x1b[32mok\x1b[0m\n"));
    assert!(merged.len() <= MAX_STREAM_CAPTURE_BYTES);
    assert!(!merged.contains("after-cap"), "达上限后后续块不得插队");
    assert!(!merged.ends_with('\x1b'));
}

#[test]
fn parse_terminals_args_validates_bounds_unknown_keys_and_clamps_max_lines() {
    assert_eq!(
        parse_terminals_args(&json!({})).expect("空对象应进入列举态"),
        TerminalsAction::List
    );
    assert_eq!(
        parse_terminals_args(&json!({ "id": "term_1" })).expect("默认行数"),
        TerminalsAction::Read {
            id: "term_1".to_owned(),
            lines: DEFAULT_READ_LINES,
        }
    );
    assert_eq!(
        parse_terminals_args(&json!({ "id": "term_1", "lines": 9999 })).expect("超大行数应钳位"),
        TerminalsAction::Read {
            id: "term_1".to_owned(),
            lines: MAX_READ_LINES,
        }
    );
    for bad in [
        json!("not-object"),
        json!({ "lines": 10 }),
        json!({ "id": "   " }),
        json!({ "id": "term 1" }),
        json!({ "id": "term_1", "lines": 0 }),
        json!({ "id": "term_1", "lines": -5 }),
        json!({ "id": "term_1", "lines": 1.5 }),
        json!({ "id": "term_1", "lines": "80" }),
        json!({ "id": "term_1", "extra": true }),
    ] {
        assert!(
            parse_terminals_args(&bad).is_err(),
            "非法入参必须拒绝：{bad}"
        );
    }
}

#[test]
fn write_spill_log_safely_rejects_intermediate_and_leaf_symlink_or_junction_ancestors() {
    let base = TempDir::new().expect("创建临时根失败");
    let root = base.path().join("logs_root");
    let outside = base.path().join("outside");
    let outside_existing = outside.join("existing_sub");
    let scratch = base.path().join("scratch");
    fs::create_dir_all(&root).expect("创建 logs_root 失败");
    fs::create_dir_all(&outside_existing).expect("创建 outside/existing_sub 失败");
    fs::create_dir_all(&scratch).expect("创建 scratch 失败");

    let link_out = root.join("link_out");
    create_dir_link(&link_out, &outside);
    let dangling = root.join("dangling_link");
    create_dangling_dir_link(&dangling, &scratch);

    // 1. 末级目录本身为符号链接/目录联接
    assert!(
        write_spill_log_safely(&link_out, "leak-1").is_err(),
        "末级符号链接/目录联接必须拒绝"
    );
    // 2. 中间祖先为符号链接/目录联接且尾部尚未存在
    assert!(
        write_spill_log_safely(&link_out.join("nested").join("deep"), "leak-2").is_err(),
        "中间祖先为符号链接/目录联接且尾部不存在时必须拒绝"
    );
    // 3. 中间祖先为符号链接/目录联接且其下子目录在目标区外已存在
    assert!(
        write_spill_log_safely(&link_out.join("existing_sub"), "leak-3").is_err(),
        "经符号链接/目录联接访问区外已存在子目录必须拒绝"
    );
    assert!(
        write_spill_log_safely(&link_out.join("existing_sub").join("child"), "leak-4").is_err(),
        "经符号链接/目录联接在区外已存在子目录下新建目录必须拒绝"
    );
    // 4. 悬空符号链接/目录联接作为祖先
    assert!(
        write_spill_log_safely(&dangling.join("sub"), "leak-5").is_err(),
        "悬空符号链接/目录联接祖先必须拒绝"
    );

    // 确认区外目录零副作用：不得新建子目录或写入任何日志文件
    assert!(!outside.join("nested").exists(), "不得穿透链接建 nested");
    assert!(
        !outside_existing.join("child").exists(),
        "不得穿透链接在 existing_sub 下建 child"
    );
    assert_eq!(
        fs::read_dir(&outside).expect("读 outside 失败").count(),
        1,
        "outside 中只应保留初始 existing_sub"
    );
    assert_eq!(
        fs::read_dir(&outside_existing)
            .expect("读 outside/existing_sub 失败")
            .count(),
        0,
        "outside/existing_sub 中不得写入任何日志文件"
    );
}

#[test]
fn write_spill_log_safely_creates_nested_real_dirs_and_writes_log_file() {
    let base = TempDir::new().expect("创建临时根失败");
    let target_dir = base.path().join("real").join("nested").join("logs");

    let saved = write_spill_log_safely(&target_dir, "hello spill log\n")
        .expect("真实多级目录应允许安全创建并写入溢写日志");
    let saved_path = Path::new(&saved);
    assert!(saved_path.is_file(), "日志文件应真实存在: {saved}");
    assert_eq!(
        fs::read_to_string(saved_path).expect("读取日志文件失败"),
        "hello spill log\n"
    );
}
