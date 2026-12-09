#![forbid(unsafe_code)]
//! 受工作区沙箱与审批策略约束的内置文件工具集（见 ADR-0012 第 1 节与 T-027 规格）。
//!
//! 导出 `file_read`、`file_write`、`file_edit`、`file_list` 四个 `agent_core::Tool` 实现与
//! 统一装配入口 [`builtin_fs_tools`]。

mod edit;
mod helpers;
mod list;
mod read;
mod restore;
mod sandbox;
mod write;

use std::sync::Arc;

use agent_core::{Tool, ToolPolicyMetadata};
pub use workspace_sandbox::SandboxError;

pub use crate::edit::FileEditTool;
pub use crate::list::FileListTool;
pub use crate::read::FileReadTool;
pub use crate::restore::{
    RestoreBatch, RestoreConfig, RestoreExecutionSummary, RestoreFilePlan, execute_restore,
    execute_restore_batches, preflight_restore,
};
pub use crate::sandbox::{
    FsSandboxConfig, OutsidePolicy, snapshot_path_key, workspace_roots_equivalent,
};
pub use crate::write::FileWriteTool;

use crate::sandbox::FsSandbox;

/// `file_read` 工具名称。
pub const TOOL_FILE_READ: &str = "file_read";
/// `file_write` 工具名称。
pub const TOOL_FILE_WRITE: &str = "file_write";
/// `file_edit` 工具名称。
pub const TOOL_FILE_EDIT: &str = "file_edit";
/// `file_list` 工具名称。
pub const TOOL_FILE_LIST: &str = "file_list";

/// `file_read` 最终返回文本总字节上限（含行号前缀与截断提示，64 KiB）。
pub const MAX_READ_OUTPUT_BYTES: usize = 65_536;
/// `file_read` 默认读取行数。
pub const DEFAULT_READ_LIMIT: usize = 200;
/// `file_read` 单次最多读取行数。
pub const MAX_READ_LIMIT: usize = 1_000;
/// `file_write` 写入内容上限（2 MiB）。
pub const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024;
/// `file_edit` 目标文件大小上限（2 MiB）。
pub const MAX_EDIT_FILE_BYTES: usize = 2 * 1024 * 1024;
/// `file_list` 默认递归深度。
pub const DEFAULT_LIST_MAX_DEPTH: usize = 2;
/// `file_list` 最大递归深度。
pub const MAX_LIST_DEPTH: usize = 5;
/// `file_list` 默认返回条目上限。
pub const DEFAULT_LIST_LIMIT: usize = 200;
/// `file_list` 最大返回条目上限。
pub const MAX_LIST_LIMIT: usize = 500;

/// 返回全部 4 个内置文件工具的 `(工具名, 声明式策略元数据)` 清单（与 `Tool::policy_metadata` 单源同步）。
#[must_use]
pub fn builtin_fs_tool_metadata() -> Vec<(&'static str, ToolPolicyMetadata)> {
    vec![
        (TOOL_FILE_READ, FileReadTool::policy_metadata_spec()),
        (TOOL_FILE_WRITE, FileWriteTool::policy_metadata_spec()),
        (TOOL_FILE_EDIT, FileEditTool::policy_metadata_spec()),
        (TOOL_FILE_LIST, FileListTool::policy_metadata_spec()),
    ]
}

/// 校验配置并构造全部 4 个内置文件沙箱工具（共享同一份规范化路径边界校验器）。
///
/// # Errors
/// 当 `workspace_root` 或任意 `extra_allowed_roots` 不存在、不是目录或无法规范化时返回 [`SandboxError`]。
pub fn builtin_fs_tools(config: FsSandboxConfig) -> Result<Vec<Arc<dyn Tool>>, SandboxError> {
    let sandbox = Arc::new(FsSandbox::new(config)?);
    Ok(vec![
        Arc::new(FileReadTool::from_sandbox(Arc::clone(&sandbox))),
        Arc::new(FileWriteTool::from_sandbox(Arc::clone(&sandbox))),
        Arc::new(FileEditTool::from_sandbox(Arc::clone(&sandbox))),
        Arc::new(FileListTool::from_sandbox(sandbox)),
    ])
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use agent_core::{
        CancelSource, CancelToken, CoreError, PathArgAccess, SessionAlwaysScope, Tool,
        ToolCallContext, ToolOutput, ToolResultContent,
    };
    use serde_json::{Value, json};
    use tempfile::TempDir;
    use toml::Table;
    use workspace_sandbox::SandboxError;

    use super::{
        FileEditTool, FileListTool, FileReadTool, FileWriteTool, FsSandboxConfig,
        MAX_READ_OUTPUT_BYTES, MAX_WRITE_BYTES, OutsidePolicy, TOOL_FILE_EDIT, TOOL_FILE_LIST,
        TOOL_FILE_READ, TOOL_FILE_WRITE, builtin_fs_tool_metadata, builtin_fs_tools,
    };

    fn make_call(tool_name: &str, arguments: Value) -> ToolCallContext {
        ToolCallContext {
            session_id: "sess_unit".into(),
            step_index: 0,
            tool_use_id: "call_unit".into(),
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
                ToolResultContent::Image(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn manifest_and_lib_enforce_workspace_lints_and_forbid_unsafe() {
        let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let manifest_raw = fs::read_to_string(&manifest_path).expect("读取 Cargo.toml 失败");
        let manifest: Table = manifest_raw.parse().expect("Cargo.toml 不是合法 TOML");

        let workspace_lints = manifest
            .get("lints")
            .and_then(|v| v.as_table())
            .and_then(|t| t.get("workspace"))
            .and_then(|v| v.as_bool());
        assert_eq!(
            workspace_lints,
            Some(true),
            "crates/tool-fs/Cargo.toml 必须显式配置 [lints] workspace = true"
        );

        let deps = manifest
            .get("dependencies")
            .and_then(|v| v.as_table())
            .expect("缺少 [dependencies]");
        let allowed = [
            "agent-core",
            "serde",
            "serde_json",
            "tokio",
            "workspace-sandbox",
        ];
        for key in deps.keys() {
            assert!(
                allowed.contains(&key.as_str()),
                "tool-fs 发现未经允许的运行期依赖: {key}"
            );
        }

        let lib_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs");
        let lib_src = fs::read_to_string(&lib_path).expect("读取 src/lib.rs 失败");
        let first_line = lib_src.lines().next().expect("src/lib.rs 不应为空");
        assert_eq!(
            first_line.trim(),
            "#![forbid(unsafe_code)]",
            "src/lib.rs 顶行必须声明 #![forbid(unsafe_code)]"
        );
    }

    #[test]
    fn builtin_tools_and_path_specs_align_with_adr_0012() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let tools = builtin_fs_tools(FsSandboxConfig::new(temp.path())).expect("初始化工具集失败");
        assert_eq!(tools.len(), 4);

        let names: Vec<String> = tools.iter().map(|t| t.definition().name).collect();
        assert_eq!(
            names,
            vec![
                TOOL_FILE_READ,
                TOOL_FILE_WRITE,
                TOOL_FILE_EDIT,
                TOOL_FILE_LIST
            ]
        );

        let expected_meta = builtin_fs_tool_metadata();
        assert_eq!(expected_meta.len(), 4);
        for (tool, (expected_name, expected_policy)) in tools.iter().zip(expected_meta.iter()) {
            let def = tool.definition();
            assert_eq!(def.name, *expected_name);
            assert_eq!(def.strict, None);
            assert_eq!(def.input_schema["type"], "object");
            let required = def.input_schema["required"]
                .as_array()
                .expect("schema 缺少 required");
            assert!(
                required.iter().any(|v| v.as_str() == Some("path")),
                "工具 `{}` 必须声明 path 为必填参数",
                def.name
            );
            let meta = tool.policy_metadata();
            assert_eq!(&meta, expected_policy);
            assert!(meta.declared);
            assert!(meta.command_args.is_empty());
            assert_eq!(meta.session_always, SessionAlwaysScope::WorkspacePath);
            assert_eq!(meta.path_args.len(), 1);
            assert_eq!(meta.path_args[0].key, "path");
            assert!(meta.path_args[0].required);
            let expected_access = match def.name.as_str() {
                TOOL_FILE_READ | TOOL_FILE_LIST => PathArgAccess::Read,
                TOOL_FILE_WRITE | TOOL_FILE_EDIT => PathArgAccess::Write,
                other => panic!("未知内置文件工具: {other}"),
            };
            assert_eq!(meta.path_args[0].access, expected_access);
        }

        let missing = temp.path().join("nonexistent_ws");
        assert!(matches!(
            builtin_fs_tools(FsSandboxConfig::new(&missing)),
            Err(SandboxError::InvalidWorkspaceRoot { .. })
        ));
    }

    #[tokio::test]
    async fn file_read_handles_offset_limit_crlf_utf8_chunk_split_and_64kib_cap() {
        let temp = TempDir::new().expect("创建临时目录失败");
        // 1. 常规 LF/CRLF 混合与分页读取
        let sample = temp.path().join("sample.txt");
        fs::write(&sample, "line1\r\nline2\nline3\r\nline4\n").expect("写入 sample 失败");
        let tool = FileReadTool::new(FsSandboxConfig::new(temp.path())).expect("初始化失败");

        let out = tool
            .execute(
                make_call(
                    TOOL_FILE_READ,
                    json!({ "path": "sample.txt", "offset": 2, "limit": 2 }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取不应返回 CoreError");
        assert!(!out.is_error, "正常分页读取应成功: {}", output_text(&out));
        let text = output_text(&out);
        assert!(text.contains("2| line2"), "应含第 2 行: {text}");
        assert!(text.contains("3| line3"), "应含第 3 行: {text}");
        assert!(!text.contains("1| line1"), "不应含第 1 行: {text}");
        assert!(!text.contains("4| line4"), "不应含第 4 行: {text}");
        assert!(
            text.contains("[已截断：共 4 行，当前展示第 2-3 行；可使用 offset/limit 继续读取]"),
            "应含标准截断提示: {text}"
        );

        // 2. 边界非法参数返回 is_error: true
        for bad_args in [
            json!({}),
            json!({ "path": 123 }),
            json!({ "path": "sample.txt", "offset": 0 }),
            json!({ "path": "sample.txt", "offset": -1 }),
            json!({ "path": "sample.txt", "offset": 1.5 }),
            json!({ "path": "sample.txt", "limit": 0 }),
            json!({ "path": "sample.txt", "limit": "5" }),
            json!("not-an-object"),
        ] {
            let err_out = tool
                .execute(
                    make_call(TOOL_FILE_READ, bad_args.clone()),
                    CancelToken::default(),
                    agent_core::ToolProgress::noop(),
                )
                .await
                .expect("非法参数应返回业务 ToolOutput 而非 CoreError");
            assert!(
                err_out.is_error,
                "非法参数 {bad_args} 应返回 is_error: true"
            );
        }

        // 3. 跨 8 KiB 分块边界的多字节 UTF-8 字符与 CRLF 拆块应正确无损解码
        let mut cross_chunk = "a".repeat(8191);
        cross_chunk.push('中'); // 3 字节 UTF-8 横跨 8192 边界
        cross_chunk.push_str("\r\n第二行\n");
        fs::write(temp.path().join("split_utf8.txt"), &cross_chunk).expect("写入失败");
        let utf8_out = tool
            .execute(
                make_call(TOOL_FILE_READ, json!({ "path": "split_utf8.txt" })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取不应返回 CoreError");
        assert!(
            !utf8_out.is_error,
            "跨块多字节 UTF-8 应正常解码: {}",
            output_text(&utf8_out)
        );
        let utf8_text = output_text(&utf8_out);
        assert!(utf8_text.contains('中'));
        assert!(utf8_text.contains("2| 第二行"));

        // 跨 8 KiB 边界拆开的 \r\n（8191 字节 'b' + '\r' + '\n'）不应残留 '\r'
        let crlf_split = format!("{}\r\nnext\n", "b".repeat(8191));
        fs::write(temp.path().join("split_crlf.txt"), crlf_split).expect("写入失败");
        let crlf_out = tool
            .execute(
                make_call(TOOL_FILE_READ, json!({ "path": "split_crlf.txt" })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取失败");
        assert!(!crlf_out.is_error);
        let crlf_text = output_text(&crlf_out);
        assert!(!crlf_text.contains('\r'), "跨块 CRLF 不应残留 \\r");
        assert!(crlf_text.contains("2| next"));

        // 4. limit 超过 1000 自动钳位到 1000
        let many_lines: String = (1..=1050).map(|i| format!("row-{i}\n")).collect();
        fs::write(temp.path().join("many.txt"), many_lines).expect("写入失败");
        let many_out = tool
            .execute(
                make_call(
                    TOOL_FILE_READ,
                    json!({ "path": "many.txt", "offset": 1, "limit": 1500 }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取失败");
        assert!(!many_out.is_error);
        let many_text = output_text(&many_out);
        assert!(many_text.len() <= MAX_READ_OUTPUT_BYTES);
        assert!(many_text.contains("1000| row-1000"));
        assert!(!many_text.contains("1001| row-1001"));
        assert!(many_text.contains("共 1050 行"));

        // 5. 多行中文超 64 KiB 总输出严格 <= 65536 字节（含行号与截断提示）
        let big_zh: String = (1..=950)
            .map(|i| format!("第{i}行：测试多字节中文内容用于验证六十四千字节总上限。\n"))
            .collect();
        assert!(big_zh.len() > MAX_READ_OUTPUT_BYTES);
        fs::write(temp.path().join("big_zh.txt"), big_zh).expect("写入失败");
        let big_out = tool
            .execute(
                make_call(
                    TOOL_FILE_READ,
                    json!({ "path": "big_zh.txt", "limit": 1000 }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取失败");
        assert!(!big_out.is_error);
        let big_text = output_text(&big_out);
        assert!(
            big_text.len() <= MAX_READ_OUTPUT_BYTES,
            "最终返回字节数 {} 超过 65536 上限",
            big_text.len()
        );
        assert!(big_text.contains("[已截断：共 950 行，当前展示第 1-"));

        // 6. 空文件与 offset 越界均返回可读非错结果
        fs::write(temp.path().join("empty.txt"), "").expect("写入空文件失败");
        let empty_out = tool
            .execute(
                make_call(TOOL_FILE_READ, json!({ "path": "empty.txt" })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取空文件失败");
        assert!(!empty_out.is_error);
        assert_eq!(output_text(&empty_out), "");

        let past_eof = tool
            .execute(
                make_call(
                    TOOL_FILE_READ,
                    json!({ "path": "sample.txt", "offset": 99 }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取越界行号失败");
        assert!(!past_eof.is_error);
        assert!(output_text(&past_eof).contains("共 4 行"));
    }

    #[tokio::test]
    async fn file_read_rejects_binary_invalid_utf8_and_directories() {
        let temp = TempDir::new().expect("创建临时目录失败");
        fs::create_dir_all(temp.path().join("subdir")).expect("创建目录失败");
        fs::write(temp.path().join("nul_early.bin"), b"abc\0def").expect("写入失败");
        let mut nul_late = vec![b'x'; 9000];
        nul_late.push(0);
        fs::write(temp.path().join("nul_late.bin"), nul_late).expect("写入失败");
        fs::write(temp.path().join("bad_utf8.bin"), [0xFF, 0xFE, 0xFD]).expect("写入失败");
        fs::write(temp.path().join("truncated_utf8.bin"), [b'a', 0xE4, 0xB8]).expect("写入失败");

        let tool = FileReadTool::new(FsSandboxConfig::new(temp.path())).expect("初始化失败");
        for path in [
            "subdir",
            ".",
            "nul_early.bin",
            "nul_late.bin",
            "bad_utf8.bin",
            "truncated_utf8.bin",
            "missing.txt",
        ] {
            let out = tool
                .execute(
                    make_call(TOOL_FILE_READ, json!({ "path": path })),
                    CancelToken::default(),
                    agent_core::ToolProgress::noop(),
                )
                .await
                .expect("应返回业务错误而非 CoreError");
            assert!(out.is_error, "路径 `{path}` 应返回 is_error: true");
        }
    }

    #[tokio::test]
    async fn file_write_creates_parents_and_enforces_2mib_cap() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let tool = FileWriteTool::new(FsSandboxConfig::new(temp.path())).expect("初始化失败");

        let out = tool
            .execute(
                make_call(
                    TOOL_FILE_WRITE,
                    json!({ "path": "nested/dir/hello.txt", "content": "你好，世界\n" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("写入失败");
        assert!(!out.is_error, "合法写入应成功: {}", output_text(&out));
        assert_eq!(
            fs::read_to_string(temp.path().join("nested/dir/hello.txt")).expect("读取验证失败"),
            "你好，世界\n"
        );

        // 超过 2 MiB 必须拒绝且不得创建父目录
        let too_large = "a".repeat(MAX_WRITE_BYTES + 1);
        let err_out = tool
            .execute(
                make_call(
                    TOOL_FILE_WRITE,
                    json!({ "path": "should_not_exist/huge.txt", "content": too_large }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(err_out.is_error);
        assert!(
            !temp.path().join("should_not_exist").exists(),
            "超限写入拒绝时不得提前创建父目录"
        );

        // 写入到已有目录应被拒绝
        let dir_out = tool
            .execute(
                make_call(TOOL_FILE_WRITE, json!({ "path": "nested", "content": "x" })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(dir_out.is_error);
    }

    #[tokio::test]
    async fn file_write_overwrite_truncates_old_bytes_and_file_edit_shrinks_cleanly() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let writer = FileWriteTool::new(FsSandboxConfig::new(temp.path())).expect("初始化失败");
        let editor = FileEditTool::new(FsSandboxConfig::new(temp.path())).expect("初始化失败");

        // 1. file_write 先写较长内容，再覆写更短内容与空串，锁定 .truncate(true) 与已有文件核验路径
        let target = temp.path().join("overwrite.txt");
        let long_content = "0123456789abcdefghijklmnopqrstuvwxyz_tail_bytes\n";
        let first = writer
            .execute(
                make_call(
                    TOOL_FILE_WRITE,
                    json!({ "path": "overwrite.txt", "content": long_content }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("首次写入失败");
        assert!(!first.is_error);
        assert_eq!(
            fs::read(&target).expect("读取验证失败"),
            long_content.as_bytes()
        );

        let shorter = writer
            .execute(
                make_call(
                    TOOL_FILE_WRITE,
                    json!({ "path": "overwrite.txt", "content": "hi" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("覆写更短内容失败");
        assert!(
            !shorter.is_error,
            "覆写已有文件应成功: {}",
            output_text(&shorter)
        );
        let bytes_after_short = fs::read(&target).expect("读取覆写结果失败");
        assert_eq!(
            bytes_after_short, b"hi",
            "覆写为更短内容后磁盘不得残留旧尾部字节"
        );

        let cleared = writer
            .execute(
                make_call(
                    TOOL_FILE_WRITE,
                    json!({ "path": "overwrite.txt", "content": "" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("覆写空串失败");
        assert!(!cleared.is_error);
        assert_eq!(fs::read(&target).expect("读取清空结果失败"), b"");

        // 2. file_edit 将较长片段替换为更短文本与空串，锁定写回 .truncate(true) 缩短文件长度
        let edit_target = temp.path().join("shrink.txt");
        fs::write(
            &edit_target,
            "header\nvery_long_segment_that_must_be_truncated_cleanly\nfooter\n",
        )
        .expect("写入初始文件失败");

        let shorten_out = editor
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({
                        "path": "shrink.txt",
                        "old_string": "very_long_segment_that_must_be_truncated_cleanly",
                        "new_string": "ok"
                    }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("缩短替换失败");
        assert!(!shorten_out.is_error);
        assert_eq!(
            fs::read(&edit_target).expect("读取缩短结果失败"),
            b"header\nok\nfooter\n"
        );

        let delete_out = editor
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({
                        "path": "shrink.txt",
                        "old_string": "ok\n",
                        "new_string": ""
                    }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("替换为空串失败");
        assert!(!delete_out.is_error);
        assert_eq!(
            fs::read(&edit_target).expect("读取删除片段结果失败"),
            b"header\nfooter\n"
        );
    }

    #[tokio::test]
    async fn file_edit_validates_matches_replace_all_size_and_binary() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let target = temp.path().join("code.rs");
        fs::write(&target, "let a = 1;\nlet b = 1;\n").expect("写入失败");

        let tool = FileEditTool::new(FsSandboxConfig::new(temp.path())).expect("初始化失败");

        // 空 old_string 拒绝
        let empty_out = tool
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({ "path": "code.rs", "old_string": "", "new_string": "x" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(empty_out.is_error);

        // 未命中拒绝
        let miss_out = tool
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({ "path": "code.rs", "old_string": "not_here", "new_string": "x" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(miss_out.is_error);

        // 多处命中且 replace_all = false 拒绝且不改磁盘
        let multi_out = tool
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({ "path": "code.rs", "old_string": "= 1;", "new_string": "= 2;" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(multi_out.is_error);
        assert!(output_text(&multi_out).contains("replace_all"));
        assert_eq!(
            fs::read_to_string(&target).expect("读取失败"),
            "let a = 1;\nlet b = 1;\n"
        );

        // 唯一命中替换成功
        let single_out = tool
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({ "path": "code.rs", "old_string": "let a = 1;", "new_string": "let a = 10;" }),
                ),
                CancelToken::default(),
             agent_core::ToolProgress::noop(),)
            .await
            .expect("替换失败");
        assert!(!single_out.is_error);
        assert_eq!(
            fs::read_to_string(&target).expect("读取失败"),
            "let a = 10;\nlet b = 1;\n"
        );

        // replace_all = true 全部替换
        let all_out = tool
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({
                        "path": "code.rs",
                        "old_string": "let ",
                        "new_string": "const ",
                        "replace_all": true
                    }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("替换失败");
        assert!(!all_out.is_error);
        assert_eq!(
            fs::read_to_string(&target).expect("读取失败"),
            "const a = 10;\nconst b = 1;\n"
        );

        // 超过 2 MiB 目标文件拒绝
        let huge = temp.path().join("huge.txt");
        fs::write(&huge, "z".repeat(MAX_WRITE_BYTES + 1)).expect("写入失败");
        let huge_out = tool
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({ "path": "huge.txt", "old_string": "z", "new_string": "y" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(huge_out.is_error);

        // replace_all 膨胀超 2 MiB 拒绝且不改磁盘
        let amp = temp.path().join("amp.txt");
        fs::write(&amp, "a".repeat(3000)).expect("写入失败");
        let amp_out = tool
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({
                        "path": "amp.txt",
                        "old_string": "a",
                        "new_string": "x".repeat(1000),
                        "replace_all": true
                    }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(amp_out.is_error);
        assert_eq!(fs::read_to_string(&amp).expect("读取失败").len(), 3000);

        // 二进制文件拒绝
        let bin = temp.path().join("data.bin");
        fs::write(&bin, b"hello\0world").expect("写入失败");
        let bin_out = tool
            .execute(
                make_call(
                    TOOL_FILE_EDIT,
                    json!({ "path": "data.bin", "old_string": "hello", "new_string": "hi" }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("应返回业务错误");
        assert!(bin_out.is_error);
    }

    #[tokio::test]
    async fn file_list_respects_depth_limit_order_and_denied_patterns() {
        let temp = TempDir::new().expect("创建临时目录失败");
        fs::create_dir_all(temp.path().join("a/b/c")).expect("创建目录失败");
        fs::create_dir_all(temp.path().join("secrets")).expect("创建目录失败");
        fs::write(temp.path().join("z.txt"), "z").expect("写入失败");
        fs::write(temp.path().join("a/1.txt"), "1").expect("写入失败");
        fs::write(temp.path().join("a/b/2.txt"), "2").expect("写入失败");
        fs::write(temp.path().join("a/b/c/3.txt"), "3").expect("写入失败");
        fs::write(temp.path().join(".env"), "SECRET=1").expect("写入失败");
        fs::write(temp.path().join(".env.local"), "SECRET=2").expect("写入失败");
        fs::write(temp.path().join("secrets/key.pem"), "PEM").expect("写入失败");

        let config = FsSandboxConfig::new(temp.path()).with_denied_path_patterns([
            "**/.env",
            "**/.env.*",
            "**/secrets/**",
            "secrets/**",
            "**/*.pem",
        ]);
        let tool = FileListTool::new(config).expect("初始化失败");

        // 默认 max_depth = 2：应展示 a/、a/1.txt、a/b/、z.txt，不含深度 3 的 a/b/2.txt 与任何禁用项
        let out = tool
            .execute(
                make_call(TOOL_FILE_LIST, json!({ "path": "." })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("列举失败");
        assert!(!out.is_error, "列举应成功: {}", output_text(&out));
        let text = output_text(&out);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines, vec!["a/", "a/1.txt", "a/b/", "z.txt"]);
        assert!(!text.contains(".env"));
        assert!(!text.contains("secrets"));
        assert!(!text.contains("key.pem"));
        assert!(!text.contains("[已截断"));

        // limit = 4 恰好等于可见项数量，且剩余项仅为禁用条目，不得误报截断
        let exact = tool
            .execute(
                make_call(TOOL_FILE_LIST, json!({ "path": ".", "limit": 4 })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("列举失败");
        assert!(!exact.is_error);
        assert!(!output_text(&exact).contains("[已截断"));

        // limit = 2 触发字典序截断提示
        let limited = tool
            .execute(
                make_call(
                    TOOL_FILE_LIST,
                    json!({ "path": ".", "max_depth": 4, "limit": 2 }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("列举失败");
        assert!(!limited.is_error);
        let limited_text = output_text(&limited);
        let limited_lines: Vec<&str> = limited_text.lines().collect();
        assert_eq!(
            limited_lines,
            vec!["a/", "a/1.txt", "[已截断：仅显示前 2 项]"]
        );

        // 非法参数与直接传文件/禁用目录拒绝
        for bad in [
            json!({ "path": ".", "max_depth": 0 }),
            json!({ "path": ".", "limit": 0 }),
            json!({ "path": "z.txt" }),
            json!({ "path": "secrets" }),
        ] {
            let res = tool
                .execute(
                    make_call(TOOL_FILE_LIST, bad.clone()),
                    CancelToken::default(),
                    agent_core::ToolProgress::noop(),
                )
                .await
                .expect("应返回业务错误");
            assert!(res.is_error, "参数 {bad} 应返回 is_error: true");
        }
    }

    #[tokio::test]
    async fn file_list_clamps_upper_bounds_and_handles_empty_or_all_denied_dirs() {
        // 1. max_depth > 5 自动钳位到 5：6 层嵌套目录中前 5 层可见、第 6 层不可见
        let depth_dir = TempDir::new().expect("创建深度测试目录失败");
        fs::create_dir_all(depth_dir.path().join("d1/d2/d3/d4/d5/d6")).expect("创建 6 层目录失败");
        fs::write(depth_dir.path().join("d1/d2/d3/d4/level5.txt"), "5").expect("写入 5 层文件失败");
        fs::write(depth_dir.path().join("d1/d2/d3/d4/d5/level6.txt"), "6")
            .expect("写入 6 层文件失败");

        let depth_tool =
            FileListTool::new(FsSandboxConfig::new(depth_dir.path())).expect("初始化失败");
        let depth_out = depth_tool
            .execute(
                make_call(TOOL_FILE_LIST, json!({ "path": ".", "max_depth": 10 })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("深度测试列举失败");
        assert!(!depth_out.is_error);
        let depth_lines: Vec<String> = output_text(&depth_out)
            .lines()
            .map(ToOwned::to_owned)
            .collect();
        assert_eq!(
            depth_lines,
            vec![
                "d1/",
                "d1/d2/",
                "d1/d2/d3/",
                "d1/d2/d3/d4/",
                "d1/d2/d3/d4/d5/",
                "d1/d2/d3/d4/level5.txt",
            ],
            "max_depth > 5 必须钳位至 5，不得输出第 6 层 d6/ 或 level6.txt"
        );

        // 2. limit > 500 自动钳位到 500：505 个文件时仅返回前 500 项并附截断提示
        let many_dir = TempDir::new().expect("创建条目上限测试目录失败");
        for i in 0..505 {
            fs::write(many_dir.path().join(format!("item_{i:03}.txt")), "x")
                .expect("写入条目测试文件失败");
        }
        let many_tool =
            FileListTool::new(FsSandboxConfig::new(many_dir.path())).expect("初始化失败");
        let many_out = many_tool
            .execute(
                make_call(TOOL_FILE_LIST, json!({ "path": ".", "limit": 800 })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("超限列举失败");
        assert!(!many_out.is_error);
        let many_text = output_text(&many_out);
        let many_lines: Vec<&str> = many_text.lines().collect();
        assert_eq!(many_lines.len(), 501, "应恰好返回 500 项 + 1 行截断提示");
        assert_eq!(many_lines[0], "item_000.txt");
        assert_eq!(many_lines[499], "item_499.txt");
        assert_eq!(many_lines[500], "[已截断：仅显示前 500 项]");
        assert!(!many_text.contains("item_500.txt"));

        // 3. 空目录与仅含禁用条目的目录均返回 "(空目录)" 且不泄露禁用文件名
        let empty_dir = TempDir::new().expect("创建空目录失败");
        let empty_tool =
            FileListTool::new(FsSandboxConfig::new(empty_dir.path())).expect("初始化失败");
        let empty_out = empty_tool
            .execute(
                make_call(TOOL_FILE_LIST, json!({ "path": "." })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("列举空目录失败");
        assert!(!empty_out.is_error);
        assert_eq!(output_text(&empty_out), "(空目录)");

        let denied_only_dir = TempDir::new().expect("创建全禁用目录失败");
        fs::write(denied_only_dir.path().join(".env"), "SECRET=1").expect("写入 .env 失败");
        fs::create_dir_all(denied_only_dir.path().join("secrets")).expect("创建 secrets 失败");
        fs::write(denied_only_dir.path().join("secrets/key.pem"), "PEM").expect("写入密钥失败");
        let denied_tool = FileListTool::new(
            FsSandboxConfig::new(denied_only_dir.path())
                .with_denied_path_patterns(["**/.env", "secrets/**"]),
        )
        .expect("初始化失败");
        let denied_out = denied_tool
            .execute(
                make_call(TOOL_FILE_LIST, json!({ "path": "." })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("列举全禁用目录失败");
        assert!(!denied_out.is_error);
        let denied_text = output_text(&denied_out);
        assert_eq!(denied_text, "(空目录)");
        assert!(!denied_text.contains(".env"));
        assert!(!denied_text.contains("secrets"));
    }

    #[tokio::test]
    async fn defense_in_depth_blocks_outside_denied_special_paths_and_honors_cancel() {
        let base = TempDir::new().expect("创建临时根失败");
        let workspace = base.path().join("workspace");
        let outside = base.path().join("outside");
        let extra = base.path().join("extra");
        fs::create_dir_all(&workspace).expect("创建 workspace 失败");
        fs::create_dir_all(&outside).expect("创建 outside 失败");
        fs::create_dir_all(&extra).expect("创建 extra 失败");
        fs::write(outside.join("secret.txt"), "outside").expect("写入失败");
        fs::write(outside.join(".env"), "OUTSIDE_ENV=1").expect("写入失败");
        fs::write(workspace.join(".env"), "INSIDE_ENV=1").expect("写入失败");
        fs::write(extra.join("ok.txt"), "from-extra").expect("写入失败");

        // 1. 默认 OutsidePolicy::Deny 拦截越界、禁用、非法格式路径；允许 extra_allowed_roots
        let deny_cfg = FsSandboxConfig::new(&workspace)
            .with_extra_allowed_root(&extra)
            .with_denied_path_patterns(["**/.env", "**/.env.*"]);
        let deny_tools = builtin_fs_tools(deny_cfg).expect("初始化工具集失败");

        for tool in &deny_tools {
            let name = tool.definition().name;
            for bad_path in [
                "",
                "a\0b.txt",
                "../outside/secret.txt",
                ".env",
                "C:rel.txt",
                r"\Windows\System32",
                r"\\server\share\x",
                r"\\?\UNC\server\share\x",
                r"\\.\PhysicalDrive0",
            ] {
                let args = match name.as_str() {
                    TOOL_FILE_WRITE => json!({ "path": bad_path, "content": "x" }),
                    TOOL_FILE_EDIT => {
                        json!({ "path": bad_path, "old_string": "a", "new_string": "b" })
                    }
                    _ => json!({ "path": bad_path }),
                };
                let out = tool
                    .execute(
                        make_call(&name, args),
                        CancelToken::default(),
                        agent_core::ToolProgress::noop(),
                    )
                    .await
                    .expect("纵深防御应返回业务错误而非 CoreError");
                assert!(
                    out.is_error,
                    "默认 Deny 下工具 `{name}` 必须拒绝路径 `{bad_path}`"
                );
            }
        }

        let extra_read =
            FileReadTool::new(FsSandboxConfig::new(&workspace).with_extra_allowed_root(&extra))
                .expect("初始化失败");
        let extra_out = extra_read
            .execute(
                make_call(
                    TOOL_FILE_READ,
                    json!({ "path": extra.join("ok.txt").to_string_lossy() }),
                ),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取 extra 目录应成功");
        assert!(!extra_out.is_error);
        assert!(output_text(&extra_out).contains("from-extra"));

        // 2. AllowViaApprovalGate 允许合法区外路径，但仍无条件拦截硬拒绝（含区外 .env）
        let gate_read = FileReadTool::new(
            FsSandboxConfig::new(&workspace)
                .with_denied_path_patterns(["**/.env"])
                .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate),
        )
        .expect("初始化失败");

        let ok_outside = gate_read
            .execute(
                make_call(TOOL_FILE_READ, json!({ "path": "../outside/secret.txt" })),
                CancelToken::default(),
                agent_core::ToolProgress::noop(),
            )
            .await
            .expect("读取区外文件应成功");
        assert!(!ok_outside.is_error);
        assert!(output_text(&ok_outside).contains("outside"));

        for hard_denied in [
            "../outside/.env",
            "nonexistent/../../outside/secret.txt",
            "C:rel.txt",
            r"\\server\share\x",
            r"\\.\PhysicalDrive0",
        ] {
            let blocked = gate_read
                .execute(
                    make_call(TOOL_FILE_READ, json!({ "path": hard_denied })),
                    CancelToken::default(),
                    agent_core::ToolProgress::noop(),
                )
                .await
                .expect("应返回业务错误");
            assert!(
                blocked.is_error,
                "AllowViaApprovalGate 仍必须拦截 `{hard_denied}`"
            );
        }

        // 3. 预取消 CancelToken 在 4 个工具上均返回 Err(CoreError::Cancelled)
        let cancel_source = CancelSource::new();
        cancel_source.cancel();
        for tool in &deny_tools {
            let name = tool.definition().name;
            let args = match name.as_str() {
                TOOL_FILE_WRITE => json!({ "path": "c.txt", "content": "x" }),
                TOOL_FILE_EDIT => {
                    json!({ "path": "c.txt", "old_string": "a", "new_string": "b" })
                }
                _ => json!({ "path": "." }),
            };
            let err = tool
                .execute(
                    make_call(&name, args),
                    cancel_source.token(),
                    agent_core::ToolProgress::noop(),
                )
                .await
                .expect_err("已取消 token 必须返回 Err(CoreError::Cancelled)");
            assert_eq!(err, CoreError::Cancelled);
        }
    }
}
