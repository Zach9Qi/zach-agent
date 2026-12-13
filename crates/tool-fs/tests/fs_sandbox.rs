//! 真实文件系统沙箱集成测试：
//! - 单行超 64 KiB 无任何换行符文件与多行超 64 KiB 文件的有界流式截断（总字节严格 ≤ 65536）；
//! - `file_list` 禁跟指向区外/区内目录软链接、Windows Directory Junction、循环软链接（`loop -> ..`）与跳过禁用目录；
//! - 不存在深层祖先越界软链、悬空软链、相对路径穿越与 Windows 驱动器相对/UNC/设备路径防御；
//! - 大文件读取与大目录遍历中途取消返回 `Err(CoreError::Cancelled)`。

use std::fs;
use std::path::Path;
#[cfg(windows)]
use std::process::Command;

use agent_core::estimate_text_tokens;
use agent_core::{
    CancelSource, CancelToken, CoreError, Tool, ToolCallContext, ToolOutput, ToolResultContent,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tool_fs::{
    DEFAULT_READ_MAX_BYTES, DEFAULT_READ_MAX_TOKENS, FindTool, FsSandboxConfig, GrepTool,
    OutsidePolicy, ReadTool, TOOL_EDIT, TOOL_FIND, TOOL_GREP, TOOL_READ, TOOL_WRITE,
    builtin_fs_tools,
};

/// 在临时目录内创建指向 `target` 的目录符号链接；在未开启开发者模式的非管理员 Windows 上
/// 自动回退为无需管理员权限的目录联接（`mklink /J`），确保三平台均可真实覆盖重解析点。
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

/// 在临时目录内创建真实悬空链接（`symlink_metadata` 存在但 `canonicalize` 失败）。
/// Windows 无管理员权限时利用先建目录联接再删目标目录构造真实悬空重解析点。
fn create_dangling_link(link_path: &Path, scratch_parent: &Path) {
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
        fs::remove_dir(&transient_target).expect("删除联接目标制造真实悬空重解析点应成功");
    }
}

fn make_call(tool_name: &str, arguments: Value) -> ToolCallContext {
    ToolCallContext {
        session_id: "sess_integration".into(),
        step_index: 0,
        tool_use_id: "call_integration".into(),
        tool_name: tool_name.into(),
        arguments,
    }
}

fn output_text(output: &ToolOutput) -> String {
    output
        .content
        .iter()
        .filter_map(|item| match item {
            ToolResultContent::Text(t) => Some(t.as_str()),
            ToolResultContent::Image(_) | ToolResultContent::ImageRef(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn read_single_line_over_cap_and_multiline_respect_strict_budget() {
    let temp = TempDir::new().expect("创建临时目录失败");

    // 1. 单行 150 KiB 纯 ASCII，无任何换行符
    let single_ascii = "A".repeat(150 * 1024);
    fs::write(temp.path().join("single_ascii.txt"), &single_ascii).expect("写入单行 ASCII 失败");

    // 2. 单行 ~180 KiB 纯 3 字节中文字符，无任何换行符（验证 UTF-8 字符边界安全截断）
    let single_utf8 = "汉".repeat(60 * 1024);
    assert!(single_utf8.len() > DEFAULT_READ_MAX_BYTES * 2);
    fs::write(temp.path().join("single_utf8.txt"), &single_utf8).expect("写入单行中文失败");

    // 3. 多行超 128 KiB 文件（1500 行，每行约 100 字节）
    let multiline: String = (1..=1500)
        .map(|i| format!("line-{i:04}: {}\n", "x".repeat(90)))
        .collect();
    assert!(multiline.len() > DEFAULT_READ_MAX_BYTES * 2);
    fs::write(temp.path().join("multiline_large.txt"), &multiline).expect("写入多行大文件失败");

    let reader = ReadTool::new(FsSandboxConfig::new(temp.path())).expect("初始化工具失败");

    for file in ["single_ascii.txt", "single_utf8.txt"] {
        let out = reader
            .execute(
                make_call(TOOL_READ, json!({ "path": file })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取超长单行文件不应返回 CoreError");
        assert!(!out.is_error, "文件 `{file}` 应成功读取并截断");
        let text = output_text(&out);
        assert!(
            text.len() <= DEFAULT_READ_MAX_BYTES
                && estimate_text_tokens(&text) <= DEFAULT_READ_MAX_TOKENS,
            "文件 `{file}` 最终返回超出 32 KiB / 10k tokens 上限: bytes={}",
            text.len()
        );
        assert!(text.starts_with("1| "), "应带第 1 行行号前缀");
        assert!(
            text.contains("...[+"),
            "超 2000 字符单行 `{file}` 应标注省略字符数，实际: {text}"
        );
    }

    let multi_out = reader
        .execute(
            make_call(
                TOOL_READ,
                json!({ "path": "multiline_large.txt", "offset": 1, "limit": 1000 }),
            ),
            CancelToken::default(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .expect("读取多行大文件失败");
    assert!(!multi_out.is_error);
    let multi_text = output_text(&multi_out);
    assert!(
        multi_text.len() <= DEFAULT_READ_MAX_BYTES
            && estimate_text_tokens(&multi_text) <= DEFAULT_READ_MAX_TOKENS,
        "多行大文件最终返回超出 32 KiB / 10k tokens 上限: bytes={}",
        multi_text.len()
    );
    assert!(multi_text.starts_with("1| line-0001:"));
    assert!(
        multi_text.contains("[truncated: showing lines 1-")
            && multi_text.contains("of 1500; use offset="),
        "多行大文件应准确报告总行数 1500 与续读偏移"
    );
}

#[tokio::test]
async fn file_list_never_follows_outside_or_cyclic_links_junctions_and_hides_denied_dirs() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let outside = base.path().join("outside");
    let scratch = base.path().join("scratch");
    let real_sub = workspace.join("real_sub");
    fs::create_dir_all(&real_sub).expect("创建 real_sub 失败");
    fs::create_dir_all(workspace.join("secrets/nested")).expect("创建 secrets 失败");
    fs::create_dir_all(workspace.join("deep/secrets")).expect("创建 deep/secrets 失败");
    fs::create_dir_all(&outside).expect("创建 outside 失败");
    fs::create_dir_all(&scratch).expect("创建 scratch 失败");

    fs::write(workspace.join("alpha.txt"), "ok").expect("写入 alpha 失败");
    fs::write(real_sub.join("inside_child.txt"), "inside").expect("写入 inside_child 失败");
    fs::write(workspace.join(".env"), "API_KEY=secret").expect("写入 .env 失败");
    fs::write(workspace.join("secrets/key.pem"), "PRIVATE").expect("写入 key.pem 失败");
    fs::write(workspace.join("secrets/nested/token.txt"), "TOKEN").expect("写入 token 失败");
    fs::write(workspace.join("deep/secrets/db.key"), "DBKEY").expect("写入 db.key 失败");
    fs::write(outside.join("outside_secret.txt"), "DO_NOT_LEAK").expect("写入区外文件失败");

    // 指向区外的目录软链 / Windows Junction
    let link_out = workspace.join("link_out");
    create_dir_link(&link_out, &outside);

    // 指向工作区内目录的软链 / Windows Junction（同样严禁递归跟随）
    let link_in = workspace.join("link_in");
    create_dir_link(&link_in, &real_sub);

    // 循环目录软链 / Windows Junction（real_sub/loop_parent -> workspace）
    let loop_link = real_sub.join("loop_parent");
    create_dir_link(&loop_link, &workspace);

    // 悬空重解析点
    let dangling = workspace.join("dangling_link");
    create_dangling_link(&dangling, &scratch);

    // 在 Windows 上显式核实 mklink /J 产生的目录联接能通过 read_link 识别（即便 is_symlink() 可能为 false）
    #[cfg(windows)]
    {
        let meta = fs::symlink_metadata(&link_out).expect("读取 link_out symlink_metadata 失败");
        assert!(
            meta.file_type().is_symlink() || fs::read_link(&link_out).is_ok(),
            "Windows 目录联接必须可被 symlink_metadata 或 read_link 识别"
        );
    }

    let config = FsSandboxConfig::new(&workspace).with_denied_path_patterns([
        "**/.env",
        "**/.env.*",
        "**/secrets/**",
        "secrets/**",
        "**/*.pem",
        "**/*.key",
    ]);
    let list_tool = FindTool::new(config.clone()).expect("初始化 find 失败");
    let grep_tool = GrepTool::new(config).expect("初始化 grep 失败");

    let out = list_tool
        .execute(
            make_call(TOOL_FIND, json!({ "path": ".", "depth": 5 })),
            CancelToken::default(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .expect("find 不应因循环软链或禁用目录失败");
    assert!(!out.is_error, "find 应成功完成: {}", output_text(&out));

    let text = output_text(&out);
    let lines: Vec<&str> = text.lines().collect();

    assert!(lines.contains(&"alpha.txt"), "应包含正常文件: {lines:?}");
    assert!(lines.contains(&"real_sub/"), "应包含真实子目录: {lines:?}");
    assert!(
        lines.contains(&"  inside_child.txt"),
        "应缩进展示真实子目录文件: {lines:?}"
    );

    let grep_out = grep_tool
        .execute(
            make_call(TOOL_GREP, json!({ "pattern": "secret|token|db" })),
            CancelToken::default(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .expect("grep 不应失败");
    assert!(!grep_out.is_error);
    assert_eq!(output_text(&grep_out), "[no matches]");

    // 严禁泄露任何区外内容、展开软链子项或禁用目录结构
    for forbidden in [
        "outside_secret.txt",
        "link_out",
        "link_in",
        "loop_parent",
        "dangling_link",
        ".env",
        "secrets",
        "key.pem",
        "token.txt",
        "db.key",
    ] {
        assert!(
            !text.contains(forbidden),
            "find 输出不得泄露 `{forbidden}`，实际输出:\n{text}"
        );
    }
}

#[tokio::test]
async fn symlink_escape_nonexistent_deep_ancestor_dangling_and_windows_special_paths_are_blocked() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let outside = base.path().join("outside");
    let scratch = base.path().join("scratch");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&outside).expect("创建 outside 失败");
    fs::create_dir_all(&scratch).expect("创建 scratch 失败");
    fs::write(outside.join("secret.txt"), "original-outside").expect("写入区外文件失败");

    let link_out = workspace.join("link_out");
    create_dir_link(&link_out, &outside);
    let dangling = workspace.join("dangling_link");
    create_dangling_link(&dangling, &scratch);

    // 1. 默认 OutsidePolicy::Deny 下全部越界、深层不存在祖先软链逃逸、悬空链接与 Windows 特殊路径一律拦截
    let deny_tools = builtin_fs_tools(
        FsSandboxConfig::new(&workspace).with_denied_path_patterns(["**/.env", "secrets/**"]),
    )
    .expect("初始化工具集失败");

    let blocked_paths = [
        "../outside/secret.txt",
        "../../etc/passwd",
        "nonexistent_dir/../../outside/secret.txt",
        "link_out",
        "link_out/secret.txt",
        "link_out/new.txt",
        "link_out/deep/nested/new.txt",
        "link_out/../outside/escape_new.txt",
        "dangling_link",
        "dangling_link/new.txt",
        "C:rel.txt",
        r"\Windows\System32",
        r"\\server\share\x",
        r"\\?\UNC\server\share\x",
        r"\\.\PhysicalDrive0",
        r"\??\C:\Windows\win.ini",
    ];

    for tool in &deny_tools {
        let name = tool.definition().name;
        for path in blocked_paths {
            let args = match name.as_str() {
                TOOL_WRITE => json!({ "path": path, "content": "pwned" }),
                TOOL_EDIT => {
                    json!({ "path": path, "edits": [{ "old": "original", "new": "pwned" }] })
                }
                TOOL_GREP => json!({ "pattern": "x", "path": path }),
                _ => json!({ "path": path }),
            };
            let out = tool
                .execute(
                    make_call(&name, args),
                    CancelToken::default(),
                    agent_core::ToolProgress::noop(),
                )
                .await
                .expect("拦截路径应返回业务错误而非 CoreError");
            assert!(
                out.is_error,
                "工具 `{name}` 在默认 Deny 下必须拦截 `{path}`"
            );
        }
    }

    // 确认区外磁盘零副作用
    assert_eq!(
        fs::read_to_string(outside.join("secret.txt")).expect("读取区外文件失败"),
        "original-outside"
    );
    assert!(!outside.join("new.txt").exists());
    assert!(!outside.join("deep").exists());
    assert!(!outside.join("escape_new.txt").exists());

    // 2. AllowViaApprovalGate 下，悬空软链、不存在尾部穿越、UNC/设备/驱动器相对路径仍无条件拦截
    let gate_write = tool_fs::WriteTool::new(
        FsSandboxConfig::new(&workspace)
            .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate),
    )
    .expect("初始化失败");
    let gate_edit = tool_fs::EditTool::new(
        FsSandboxConfig::new(&workspace)
            .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate),
    )
    .expect("初始化失败");

    for always_blocked in [
        "dangling_link",
        "dangling_link/new.txt",
        "nonexistent_dir/../../outside/new.txt",
        "C:rel.txt",
        r"\Windows\System32",
        r"\\server\share\x",
        r"\\?\UNC\server\share\x",
        r"\\.\PhysicalDrive0",
    ] {
        let w = gate_write
            .execute(
                make_call(
                    TOOL_WRITE,
                    json!({ "path": always_blocked, "content": "x" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(
            w.is_error,
            "AllowViaApprovalGate 下 file_write 仍必须无条件拦截 `{always_blocked}`"
        );
        let e = gate_edit
            .execute(
                make_call(
                    TOOL_EDIT,
                    json!({ "path": always_blocked, "edits": [{ "old": "a", "new": "b" }] }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(
            e.is_error,
            "AllowViaApprovalGate 下 file_edit 仍必须无条件拦截 `{always_blocked}`"
        );
    }
}

#[tokio::test]
async fn cancellation_aborts_large_file_read_and_directory_list() {
    let temp = TempDir::new().expect("创建临时目录失败");

    // 准备一个约 8 MiB 的多行文本文件与一个多层目录树
    let big_file = temp.path().join("large.txt");
    let block = "abcdefghij".repeat(100) + "\n"; // 1001 字节/行
    let content = block.repeat(8 * 1024);
    fs::write(&big_file, content).expect("写入大文件失败");

    for dir_idx in 0..10 {
        let sub = temp.path().join(format!("dir_{dir_idx:02}"));
        fs::create_dir_all(&sub).expect("创建子目录失败");
        for file_idx in 0..20 {
            fs::write(sub.join(format!("f_{file_idx:02}.txt")), "x").expect("写入文件失败");
        }
    }

    let reader = ReadTool::new(FsSandboxConfig::new(temp.path())).expect("初始化读取工具失败");
    let lister = FindTool::new(FsSandboxConfig::new(temp.path())).expect("初始化查找工具失败");

    // 预取消场景直接返回 CoreError::Cancelled
    let read_cancel = CancelSource::new();
    read_cancel.cancel();
    let read_err = reader
        .execute(
            make_call(TOOL_READ, json!({ "path": "large.txt" })),
            read_cancel.token(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .expect_err("取消大文件读取必须返回 Err(CoreError::Cancelled)");
    assert_eq!(read_err, CoreError::Cancelled);

    let list_cancel = CancelSource::new();
    list_cancel.cancel();
    let list_err = lister
        .execute(
            make_call(TOOL_FIND, json!({ "path": ".", "depth": 5 })),
            list_cancel.token(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .expect_err("取消目录列举必须返回 Err(CoreError::Cancelled)");
    assert_eq!(list_err, CoreError::Cancelled);
}

#[cfg(windows)]
#[tokio::test]
async fn windows_directory_junction_metadata_behavior_is_classified_as_symlink_not_dir() {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let outside = base.path().join("outside");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&outside).expect("创建 outside 失败");
    fs::write(outside.join("junction_secret.txt"), "secret").expect("写入区外文件失败");

    // 显式通过 mklink /J 构造 Windows Directory Junction（IO_REPARSE_TAG_MOUNT_POINT）
    let junction = workspace.join("win_junction");
    let status = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &outside.to_string_lossy(),
        ])
        .status()
        .expect("调用 cmd mklink /J 应成功");
    assert!(status.success(), "mklink /J 应成功创建目录联接");

    // 实测核验标准库对 Windows Directory Junction 的元数据行为：
    // FILE_ATTRIBUTE_REPARSE_POINT 必置位且 fs::read_link 必成功；
    // 在 Windows 上不能仅凭 !is_symlink() && is_dir() 判定普通目录（若仅看这两个方法可能误判 Junction 为真实目录）。
    let meta = fs::symlink_metadata(&junction).expect("读取 Junction symlink_metadata 失败");
    assert_ne!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT,
        0,
        "Windows Junction 必须带 FILE_ATTRIBUTE_REPARSE_POINT (0x0400)"
    );
    assert!(
        fs::read_link(&junction).is_ok(),
        "Windows Junction 应可被 std::fs::read_link 识别"
    );

    let dir_entry = fs::read_dir(&workspace)
        .expect("读取 workspace 目录失败")
        .filter_map(Result::ok)
        .find(|e| e.file_name() == "win_junction")
        .expect("workspace 中应存在 win_junction 条目");
    let entry_ft = dir_entry
        .file_type()
        .expect("读取 DirEntry::file_type 失败");
    // 实测锁定 Rust 1.97.1 在 Windows 上对 mklink /J 目录联接的精确行为：
    // - 跟随语义 `fs::metadata` 将其视为目录（is_dir() == true），绝不能用于递归判定；
    // - 非跟随语义 `symlink_metadata` 与 `DirEntry::file_type` 返回 is_symlink() == true, is_dir() == false；
    // - 同时叠加 FILE_ATTRIBUTE_REPARSE_POINT (0x0400) + fs::read_link + 规范路径偏移纵深兜底。
    assert!(
        fs::metadata(&junction)
            .expect("读取 Junction metadata 失败")
            .is_dir(),
        "跟随语义下 Junction 指向真实目录"
    );
    assert!(meta.file_type().is_symlink());
    assert!(!meta.file_type().is_dir());
    assert!(entry_ft.is_symlink());
    assert!(!entry_ft.is_dir());

    let lister = FindTool::new(FsSandboxConfig::new(&workspace)).expect("初始化 find 失败");
    let out = lister
        .execute(
            make_call(TOOL_FIND, json!({ "path": ".", "depth": 5 })),
            CancelToken::default(),
            agent_core::ToolProgress::noop(),
        )
        .await
        .expect("列举不应失败");
    assert!(!out.is_error);
    let text = output_text(&out);
    assert_eq!(text, "[empty directory]");
    assert!(!text.contains("win_junction"));
    assert!(!text.contains("junction_secret.txt"));
}
