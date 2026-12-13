use std::fs;

use agent_core::{
    CancelToken, ExtractedPathArg, PathAccessKind, Tool, ToolCallContext, ToolCapability,
    ToolOutput, ToolProgress, ToolResultContent, estimate_text_tokens,
};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    DEFAULT_FIND_DEPTH, DEFAULT_FIND_LIMIT, DEFAULT_GREP_LIMIT, DEFAULT_READ_MAX_BYTES,
    DEFAULT_READ_MAX_LINES, DEFAULT_READ_MAX_TOKENS, EditTool, FindTool, FsSandboxConfig,
    GREP_MAX_LINE_CHARS, GrepTool, MAX_EDIT_FILE_BYTES, MAX_IMAGE_FILE_BYTES,
    MAX_WRITE_CONTENT_BYTES, OutsidePolicy, READ_MAX_LINE_CHARS, ReadTool, TOOL_EDIT, TOOL_FIND,
    TOOL_GREP, TOOL_READ, TOOL_WRITE, WriteTool, builtin_fs_tools,
};

fn make_call(tool_name: &str, arguments: Value) -> ToolCallContext {
    ToolCallContext {
        session_id: "sess_test_1".to_owned(),
        step_index: 0,
        tool_use_id: "call_test_1".to_owned(),
        tool_name: tool_name.to_owned(),
        arguments,
    }
}

fn output_text(output: &ToolOutput) -> &str {
    match output.content.first() {
        Some(ToolResultContent::Text(text)) => text.as_str(),
        other => panic!("期望首段文本输出，实际: {other:?}"),
    }
}

fn assert_strict_english_schema(schema: &Value, tool_name: &str) {
    assert_eq!(
        schema["additionalProperties"],
        json!(false),
        "{tool_name} 顶层 schema 必须设 additionalProperties: false"
    );
    if let Some(items) = schema["properties"]
        .as_object()
        .and_then(|props| props.values().find_map(|v| v.get("items")))
        && items.get("type") == Some(&json!("object"))
    {
        assert_eq!(
            items["additionalProperties"],
            json!(false),
            "{tool_name} 嵌套对象 schema 必须设 additionalProperties: false"
        );
    }
}

#[test]
fn builtin_tools_and_schema_contracts_align() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let tools = builtin_fs_tools(FsSandboxConfig::new(temp.path())).expect("构造 tools 失败");
    assert_eq!(tools.len(), 5);

    let names: Vec<String> = tools.iter().map(|t| t.definition().name).collect();
    assert_eq!(
        names,
        vec![TOOL_READ, TOOL_WRITE, TOOL_EDIT, TOOL_GREP, TOOL_FIND]
    );

    for tool in &tools {
        let def = tool.definition();
        assert!(def.description.is_ascii(), "{} 描述必须为纯英文", def.name);
        assert_eq!(def.strict, None);
        assert_strict_english_schema(&def.input_schema, &def.name);

        match def.name.as_str() {
            TOOL_READ => {
                assert_eq!(tool.capability(), ToolCapability::ReadOnly);
                assert_eq!(
                    tool.extract_paths(&json!({ "path": "src/lib.rs" })),
                    vec![ExtractedPathArg {
                        raw_path: "src/lib.rs".into(),
                        access: PathAccessKind::Read,
                    }]
                );
                assert!(tool.extract_paths(&json!({})).is_empty());
            }
            TOOL_WRITE | TOOL_EDIT => {
                assert_eq!(tool.capability(), ToolCapability::WorkspaceWrite);
                assert_eq!(
                    tool.extract_paths(&json!({ "path": "src/lib.rs" })),
                    vec![ExtractedPathArg {
                        raw_path: "src/lib.rs".into(),
                        access: PathAccessKind::Write,
                    }]
                );
            }
            TOOL_GREP | TOOL_FIND => {
                assert_eq!(tool.capability(), ToolCapability::ReadOnly);
                assert_eq!(
                    tool.extract_paths(&json!({})),
                    vec![ExtractedPathArg {
                        raw_path: ".".into(),
                        access: PathAccessKind::Read,
                    }]
                );
                assert_eq!(
                    tool.extract_paths(&json!({ "path": "src" })),
                    vec![ExtractedPathArg {
                        raw_path: "src".into(),
                        access: PathAccessKind::Read,
                    }]
                );
            }
            other => panic!("未知工具 {other}"),
        }
    }
}

#[tokio::test]
async fn read_handles_lines_truncation_bom_empty_offset_and_readonly_roots() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let ro_dir = TempDir::new().expect("创建只读日志目录失败");
    let log_file = ro_dir.path().join("exec.log");
    fs::write(&log_file, "lineA\nlineB\nlineC\n").expect("写日志文件失败");

    fs::write(temp.path().join("empty.txt"), "").expect("写空文件失败");
    fs::write(
        temp.path().join("sample.txt"),
        format!(
            "\u{FEFF}first\r\n{}\r\nthird\r\n",
            "a".repeat(READ_MAX_LINE_CHARS + 42)
        ),
    )
    .expect("写 sample.txt 失败");

    let reader =
        ReadTool::new(FsSandboxConfig::new(temp.path()).with_read_only_root(ro_dir.path()))
            .expect("初始化 ReadTool 失败");

    // 未知入参拒绝
    let bad = reader
        .execute(
            make_call(TOOL_READ, json!({ "path": "sample.txt", "extra": 1 })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(bad.is_error);

    // 空文件
    let empty_out = reader
        .execute(
            make_call(TOOL_READ, json!({ "path": "empty.txt" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!empty_out.is_error);
    assert_eq!(output_text(&empty_out), "[empty file]");

    // BOM + CRLF + 超 2000 字符行截断 + 行号格式 `{n}| `
    let text_out = reader
        .execute(
            make_call(
                TOOL_READ,
                json!({ "path": "sample.txt", "offset": 1, "limit": 10 }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!text_out.is_error);
    let body = output_text(&text_out);
    assert!(body.starts_with("1| first\n2| "));
    assert!(body.contains("...[+42 chars]"));
    assert!(body.ends_with("\n3| third"));

    // 越界 offset
    let oob = reader
        .execute(
            make_call(TOOL_READ, json!({ "path": "sample.txt", "offset": 99 })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(oob.is_error);
    assert!(output_text(&oob).contains("out of range: file has 3 lines"));

    // 分页截断
    let page = reader
        .execute(
            make_call(
                TOOL_READ,
                json!({ "path": "sample.txt", "offset": 1, "limit": 2 }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(output_text(&page).contains("use offset=3 to continue"));

    // 只读外部根目录可读
    let ro_out = reader
        .execute(
            make_call(
                TOOL_READ,
                json!({ "path": log_file.to_string_lossy(), "offset": 2, "limit": 1 }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!ro_out.is_error);
    assert!(output_text(&ro_out).contains("2| lineB"));
    assert!(output_text(&ro_out).contains("use offset=3 to continue"));
}

fn sample_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out
}

fn sample_jpeg_bytes(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x08, 0x08];
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[0x01, 0xFF, 0xD9]);
    out
}

#[tokio::test]
async fn read_handles_images_and_rejects_oversized_or_binary_text() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let valid_png = sample_png_bytes(4, 3);
    let valid_jpeg = sample_jpeg_bytes(2, 5);
    fs::write(temp.path().join("logo.png"), &valid_png).expect("写 png 失败");
    fs::write(temp.path().join("photo.JPG"), &valid_jpeg).expect("写 jpg 失败");
    fs::write(temp.path().join("spoofed.png"), &valid_jpeg).expect("写伪造 png 失败");
    fs::write(temp.path().join("corrupt.png"), b"\x89PNG\r\n\x1a\nmock").expect("写损坏 png 失败");
    fs::write(temp.path().join("zero_dim.png"), sample_png_bytes(0, 4)).expect("写零宽 png 失败");
    fs::write(temp.path().join("bin.dat"), b"\x00\x01\x02\x03").expect("写 bin 失败");
    let big_img = vec![1u8; MAX_IMAGE_FILE_BYTES + 1];
    fs::write(temp.path().join("huge.webp"), &big_img).expect("写大图失败");
    fs::create_dir(temp.path().join("subdir")).expect("建目录失败");

    let reader = ReadTool::new(FsSandboxConfig::new(temp.path())).expect("初始化失败");

    let img_out = reader
        .execute(
            make_call(TOOL_READ, json!({ "path": "logo.png" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!img_out.is_error);
    assert_eq!(img_out.content.len(), 2);
    assert_eq!(
        output_text(&img_out),
        format!("[image logo.png 4x3 {}B]", valid_png.len())
    );
    assert!(matches!(
        &img_out.content[1],
        ToolResultContent::ImageRef(agent_core::ToolImageRef::LocalFile {
            display_path,
            media_type,
            width: 4,
            height: 3,
            ..
        }) if display_path == "logo.png" && media_type == "image/png"
    ));

    let jpg_out = reader
        .execute(
            make_call(TOOL_READ, json!({ "path": "photo.JPG" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!jpg_out.is_error);
    assert_eq!(
        output_text(&jpg_out),
        format!("[image photo.JPG 2x5 {}B]", valid_jpeg.len())
    );
    assert!(matches!(
        &jpg_out.content[1],
        ToolResultContent::ImageRef(agent_core::ToolImageRef::LocalFile {
            display_path,
            media_type,
            width: 2,
            height: 5,
            ..
        }) if display_path == "photo.JPG" && media_type == "image/jpeg"
    ));

    let img_range = reader
        .execute(
            make_call(TOOL_READ, json!({ "path": "logo.png", "offset": 1 })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(img_range.is_error);

    for bad_path in [
        "spoofed.png",
        "corrupt.png",
        "zero_dim.png",
        "huge.webp",
        "bin.dat",
        "subdir",
    ] {
        let out = reader
            .execute(
                make_call(TOOL_READ, json!({ "path": bad_path })),
                CancelToken::default(),
                ToolProgress::noop(),
            )
            .await
            .expect("不应 CoreError");
        assert!(out.is_error, "{bad_path} 应报错");
    }

    // 超 2000 行文本截断验证默认上限常量
    let many_lines = (1..=DEFAULT_READ_MAX_LINES + 5)
        .map(|i| format!("l{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(temp.path().join("many.txt"), many_lines).expect("写多行文件失败");
    let many_out = reader
        .execute(
            make_call(TOOL_READ, json!({ "path": "many.txt" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    let text = output_text(&many_out);
    assert!(text.len() <= DEFAULT_READ_MAX_BYTES);
    assert!(estimate_text_tokens(text) <= DEFAULT_READ_MAX_TOKENS);
    assert!(text.contains("use offset=2001 to continue"));
}

#[tokio::test]
async fn write_creates_overwrites_with_diff_and_blocks_readonly_roots() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let ro_dir = TempDir::new().expect("创建只读目录失败");
    let ro_file = ro_dir.path().join("locked.log");
    fs::write(&ro_file, "initial").expect("写只读文件失败");

    let writer =
        WriteTool::new(FsSandboxConfig::new(temp.path()).with_read_only_root(ro_dir.path()))
            .expect("初始化 WriteTool 失败");

    // 1. 新建文件（含自动建父目录）
    let created = writer
        .execute(
            make_call(
                TOOL_WRITE,
                json!({ "path": "sub/a.txt", "content": "one\ntwo\n" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!created.is_error, "{}", output_text(&created));
    assert!(output_text(&created).starts_with("created sub/a.txt (2L,"));
    assert!(created.display_text.is_none());

    // 2. 覆写已有 <= 256 KiB UTF-8 文件生成 display_text JSON diff
    let wrote = writer
        .execute(
            make_call(
                TOOL_WRITE,
                json!({ "path": "sub/a.txt", "content": "one\nchanged\n" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!wrote.is_error);
    assert!(output_text(&wrote).contains("+1/-1"));
    let diff_json = wrote.display_text.as_deref().expect("覆写应生成 JSON diff");
    let parsed: Value = serde_json::from_str(diff_json).expect("display_text 应为合法 JSON");
    assert!(!parsed["hunks"].as_array().expect("hunks 数组").is_empty());

    // 3. read_only_roots 禁止写入
    let denied_ro = writer
        .execute(
            make_call(
                TOOL_WRITE,
                json!({ "path": ro_file.to_string_lossy(), "content": "pwned" }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(denied_ro.is_error);
    assert_eq!(fs::read_to_string(&ro_file).expect("读回"), "initial");

    // 4. 超 2 MiB 拒绝
    let huge = writer
        .execute(
            make_call(
                TOOL_WRITE,
                json!({ "path": "big.txt", "content": "x".repeat(MAX_WRITE_CONTENT_BYTES + 1) }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(huge.is_error);
}

#[tokio::test]
async fn edit_supports_multiedits_bom_crlf_tolerant_matching_and_atomic_abort() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let ro_dir = TempDir::new().expect("创建只读目录失败");
    let ro_file = ro_dir.path().join("ro.txt");
    fs::write(&ro_file, "hello").expect("写 ro 失败");

    let target_file = temp.path().join("code.rs");
    let initial = "\u{FEFF}fn one() {  \r\n    let x = 1;\r\n}\r\nfn two() {\r\n    let dup = 1;\r\n    let dup = 1;\r\n}\r\n";
    fs::write(&target_file, initial.as_bytes()).expect("写 code.rs 失败");

    let editor =
        EditTool::new(FsSandboxConfig::new(temp.path()).with_read_only_root(ro_dir.path()))
            .expect("初始化 EditTool 失败");

    // 1. 原子中止：第 1 段命中，第 2 段未命中 -> 零磁盘写入且返回近似行提示
    let abort_miss = editor
        .execute(
            make_call(
                TOOL_EDIT,
                json!({
                    "path": "code.rs",
                    "edits": [
                        { "old": "let x = 1;", "new": "let x = 9;" },
                        { "old": "fn nonexistent() {\n    let x = 2;\n}", "new": "" }
                    ]
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(abort_miss.is_error);
    assert!(output_text(&abort_miss).contains("file has 7 lines"));
    assert_eq!(fs::read(&target_file).expect("读回"), initial.as_bytes());

    // 2. 多处命中未设 all: true -> 返回准确行号且零写入
    let multi_err = editor
        .execute(
            make_call(
                TOOL_EDIT,
                json!({
                    "path": "code.rs",
                    "edits": [{ "old": "let dup = 1;", "new": "let dup = 2;" }]
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(multi_err.is_error);
    assert!(output_text(&multi_err).contains("matched 2 times at lines 5, 6"));
    assert_eq!(fs::read(&target_file).expect("读回"), initial.as_bytes());

    // 3. 容错匹配（忽略行尾空白）+ all: true + 顺序多段编辑 + 保留 BOM 与 CRLF
    let ok = editor
        .execute(
            make_call(
                TOOL_EDIT,
                json!({
                    "path": "code.rs",
                    "edits": [
                        { "old": "fn one() {\n    let x = 1;\n}", "new": "fn one() {\n    let x = 42;\n}" },
                        { "old": "let dup = 1;", "new": "let dup = 2;", "all": true }
                    ]
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!ok.is_error, "{}", output_text(&ok));
    let model_text = output_text(&ok);
    assert!(
        model_text.starts_with("edited code.rs (+4 -4)"),
        "unexpected model_text: {model_text}"
    );
    assert!(ok.display_text.is_some());

    let updated = fs::read_to_string(&target_file).expect("读回更新文件");
    assert!(updated.starts_with('\u{FEFF}'), "必须保留原 UTF-8 BOM");
    assert!(updated.contains("\r\n"), "必须保留原 CRLF");
    assert!(!updated.contains("let dup = 1;"));
    assert!(updated.contains("let x = 42;"));

    // 4. read_only_roots 与超限文件拒绝
    let denied_ro = editor
        .execute(
            make_call(
                TOOL_EDIT,
                json!({
                    "path": ro_file.to_string_lossy(),
                    "edits": [{ "old": "hello", "new": "world" }]
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(denied_ro.is_error);

    let big_path = temp.path().join("oversized.txt");
    let f = fs::File::create(&big_path).expect("创建大文件");
    f.set_len((MAX_EDIT_FILE_BYTES + 1) as u64)
        .expect("设置长度失败");
    let big_err = editor
        .execute(
            make_call(
                TOOL_EDIT,
                json!({
                    "path": "oversized.txt",
                    "edits": [{ "old": "a", "new": "b" }]
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(big_err.is_error);
}

#[tokio::test]
async fn grep_supports_modes_context_gitignore_denied_patterns_and_binary_skip() {
    let temp = TempDir::new().expect("创建临时目录失败");
    fs::write(temp.path().join(".gitignore"), "ignored_dir/\n*.log\n").expect("写 gitignore 失败");
    fs::write(temp.path().join(".env"), "SECRET_TOKEN=needle\n").expect("写 .env 失败");
    fs::create_dir_all(temp.path().join("src")).expect("建 src 失败");
    fs::create_dir_all(temp.path().join("ignored_dir")).expect("建 ignored_dir 失败");
    fs::write(
        temp.path().join("ignored_dir/skip.rs"),
        "fn ignored_needle() {}\n",
    )
    .expect("写 ignored 失败");
    fs::write(temp.path().join("app.log"), "needle in log\n").expect("写 log 失败");
    fs::write(temp.path().join("src/bin.dat"), b"needle\0binary").expect("写 bin 失败");
    fs::write(
        temp.path().join("src/main.rs"),
        format!(
            "before\nmatch needle(1)\nafter\nlong needle(1) {}\nmatch NEEDLE(2)\n",
            "z".repeat(GREP_MAX_LINE_CHARS + 50)
        ),
    )
    .expect("写 main.rs 失败");

    let cfg = FsSandboxConfig::new(temp.path())
        .with_denied_path_patterns(vec![".env".to_owned(), "*.env".to_owned()]);
    let grep = GrepTool::new(cfg).expect("初始化 GrepTool 失败");

    // 1. 默认 files 模式 + 省略 path
    let files_out = grep
        .execute(
            make_call(TOOL_GREP, json!({ "pattern": "needle", "glob": "*.rs" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!files_out.is_error);
    assert_eq!(output_text(&files_out), "src/main.rs");

    // 2. content 模式 + context + ignore_case + literal + 400 字符单行截断
    let content_out = grep
        .execute(
            make_call(
                TOOL_GREP,
                json!({
                    "pattern": "needle(1)",
                    "mode": "content",
                    "context": 1,
                    "literal": true,
                    "limit": DEFAULT_GREP_LIMIT
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    let text = output_text(&content_out);
    assert!(text.contains("src/main.rs-1-before"));
    assert!(text.contains("src/main.rs:2:match needle(1)"));
    assert!(text.contains("src/main.rs-3-after"));
    assert!(text.contains("...[+"));
    assert!(!text.contains(&"z".repeat(GREP_MAX_LINE_CHARS + 10)));

    let case_out = grep
        .execute(
            make_call(
                TOOL_GREP,
                json!({
                    "pattern": "needle",
                    "mode": "count",
                    "ignore_case": true
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert_eq!(output_text(&case_out), "src/main.rs:3");

    // 3. 无匹配
    let none_out = grep
        .execute(
            make_call(TOOL_GREP, json!({ "pattern": "definitely_missing_xyz" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!none_out.is_error);
    assert_eq!(output_text(&none_out), "[no matches]");

    // 4. 越界 outside_policy 无条件拒绝直接访问 .env
    let outside_err = grep
        .execute(
            make_call(TOOL_GREP, json!({ "pattern": "x", "path": ".env" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(outside_err.is_error);

    let _unused = (OutsidePolicy::Deny, DEFAULT_FIND_DEPTH, DEFAULT_FIND_LIMIT);
}

#[tokio::test]
async fn find_renders_indented_tree_and_sorts_glob_by_mtime_descending() {
    let temp = TempDir::new().expect("创建临时目录失败");
    fs::write(temp.path().join(".gitignore"), "ignored_out/\n").expect("写 gitignore 失败");
    fs::create_dir_all(temp.path().join("crates/sub")).expect("建 crates/sub 失败");
    fs::create_dir_all(temp.path().join("ignored_out")).expect("建 ignored_out 失败");
    fs::write(temp.path().join("ignored_out/skip.ts"), "").expect("写 skip.ts 失败");
    fs::write(temp.path().join("crates/old.ts"), "old").expect("写 old.ts 失败");
    std::thread::sleep(std::time::Duration::from_millis(25));
    fs::write(temp.path().join("crates/sub/new.ts"), "new").expect("写 new.ts 失败");

    let find = FindTool::new(FsSandboxConfig::new(temp.path())).expect("初始化 FindTool 失败");

    // 1. 省略参数 -> 缩进目录树（默认 depth=2）
    let tree_out = find
        .execute(
            make_call(TOOL_FIND, json!({})),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!tree_out.is_error);
    let tree = output_text(&tree_out);
    assert!(tree.contains("crates/\n"));
    assert!(tree.contains("  old.ts\n"));
    assert!(tree.contains("  sub/"), "tree:\n{tree}");
    assert!(!tree.contains("ignored_out"));
    assert!(!tree.contains("new.ts"), "默认 depth=2 不应下钻到 depth=3");

    // 2. Glob 查找按 mtime 降序
    let glob_out = find
        .execute(
            make_call(TOOL_FIND, json!({ "pattern": "**/*.ts" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!glob_out.is_error);
    assert_eq!(output_text(&glob_out), "crates/sub/new.ts\ncrates/old.ts");
}

#[tokio::test]
async fn write_and_edit_display_diff_redacts_multiline_pem_and_crossline_secrets() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let file_path = temp.path().join("notes.txt");
    let pem_and_json_before = concat!(
        "# config note\n",
        "-----BEGIN RSA PRIVATE KEY-----\n",
        "MIIEowIBAAKCAQEASECRETBODYLINE01\n",
        "MIIEowIBAAKCAQEASECRETBODYLINE02\n",
        "MIIEowIBAAKCAQEASECRETBODYLINE03\n",
        "MIIEowIBAAKCAQEASECRETBODYLINE04\n",
        "MIIEowIBAAKCAQEASECRETBODYLINE05\n",
        "-----END RSA PRIVATE KEY-----\n",
        "line_a\nline_b\nline_c\nline_d\ntarget = old_val\n",
        "{\n  \"password\":\n    \"raw_crossline_secret_999\"\n}\n",
    );
    fs::write(&file_path, pem_and_json_before).expect("写初始文件失败");

    let sandbox = FsSandboxConfig::new(temp.path());
    let edit = EditTool::new(sandbox.clone()).expect("初始化 EditTool 失败");
    let write = WriteTool::new(sandbox).expect("初始化 WriteTool 失败");

    // edit 修改距 BEGIN > 3 行的 PEM 尾部后内容，确认整块 PEM 与跨行 JSON 凭据均未泄漏到 display_text。
    let edit_out = edit
        .execute(
            make_call(
                TOOL_EDIT,
                json!({
                    "path": "notes.txt",
                    "edits": [{ "old": "target = old_val", "new": "target = new_val" }]
                }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!edit_out.is_error);
    let edit_display = edit_out
        .display_text
        .as_deref()
        .expect("edit 应生成 display_text");
    assert!(!edit_display.contains("MIIEowIBAAKCAQEASECRETBODYLINE"));
    assert!(!edit_display.contains("raw_crossline_secret_999"));
    assert!(edit_display.contains("target = new_val"));
    let parsed_edit: Value =
        serde_json::from_str(edit_display).expect("display_text 应为合法 JSON");
    assert!(parsed_edit["hunks"].is_array());

    // write 覆写包含跨行 PEM 与 JSON 秘密的文件时同样在 display_text 完整脱敏。
    let pem_after = concat!(
        "# config note updated\n",
        "-----BEGIN RSA PRIVATE KEY-----\n",
        "MIIEowIBAAKCAQEANEWPEMSECRET888\n",
        "-----END RSA PRIVATE KEY-----\n",
        "{\n  \"password\":\n    \"raw_crossline_secret_new\"\n}\n",
    );
    let write_out = write
        .execute(
            make_call(
                TOOL_WRITE,
                json!({ "path": "notes.txt", "content": pem_after }),
            ),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!write_out.is_error);
    let write_display = write_out
        .display_text
        .as_deref()
        .expect("write 覆写应生成 display_text");
    assert!(!write_display.contains("MIIEowIBAAKCAQEASECRETBODYLINE"));
    assert!(!write_display.contains("MIIEowIBAAKCAQEANEWPEMSECRET888"));
    assert!(!write_display.contains("raw_crossline_secret_new"));
    let parsed_write: Value =
        serde_json::from_str(write_display).expect("write display_text 应为合法 JSON");
    assert!(parsed_write["hunks"].is_array());
}

fn minimal_png_header(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R',
    ];
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
    out
}

#[tokio::test]
async fn read_image_rejects_decompression_bombs_but_allows_large_valid_images() {
    let temp = TempDir::new().expect("创建临时目录失败");
    fs::write(
        temp.path().join("valid_4k.png"),
        minimal_png_header(4000, 3000),
    )
    .expect("写入合法大图失败");
    fs::write(
        temp.path().join("wide_bomb.png"),
        minimal_png_header(agent_core::MAX_IMAGE_RAW_DIMENSION + 1, 16),
    )
    .expect("写入超宽炸弹图失败");
    fs::write(
        temp.path().join("area_bomb.png"),
        minimal_png_header(12_000, 12_000),
    )
    .expect("写入超大像素炸弹图失败");

    let read = ReadTool::new(FsSandboxConfig::new(temp.path())).expect("初始化 ReadTool 失败");

    let ok_out = read
        .execute(
            make_call(TOOL_READ, json!({ "path": "valid_4k.png" })),
            CancelToken::default(),
            ToolProgress::noop(),
        )
        .await
        .expect("不应 CoreError");
    assert!(!ok_out.is_error, "4000x3000 合法大图应放行交水化缩放");
    assert!(ok_out.content.iter().any(|item| matches!(
        item,
        ToolResultContent::ImageRef(agent_core::ToolImageRef::LocalFile {
            width: 4000,
            height: 3000,
            ..
        })
    )));

    for bomb in ["wide_bomb.png", "area_bomb.png"] {
        let err_out = read
            .execute(
                make_call(TOOL_READ, json!({ "path": bomb })),
                CancelToken::default(),
                ToolProgress::noop(),
            )
            .await
            .expect("不应 CoreError");
        assert!(err_out.is_error, "解压缩炸弹 {bomb} 必须返回 is_error=true");
        assert!(
            output_text(&err_out).contains("invalid image file"),
            "预期错误文案包含 invalid image file，实际：{}",
            output_text(&err_out)
        );
    }
}

#[tokio::test]
async fn read_tool_records_local_image_snapshot_under_tool_use_id_before_disk_mutation() {
    use std::sync::{Arc, Mutex};

    use agent_core::{CapturedLocalImage, ImageFormat, LocalImageSnapshotRecorder, ToolImageRef};

    #[derive(Default)]
    struct CaptureRecorder {
        captured: Mutex<Vec<CapturedLocalImage>>,
    }

    impl LocalImageSnapshotRecorder for CaptureRecorder {
        fn record_local_image(&self, snapshot: CapturedLocalImage) {
            self.captured.lock().unwrap().push(snapshot);
        }
    }

    let temp = TempDir::new().expect("创建临时目录失败");
    let v1_bytes = minimal_png_header(32, 24);
    let img_path = temp.path().join("shot.png");
    fs::write(&img_path, &v1_bytes).expect("写入 v1 PNG 失败");

    let recorder = Arc::new(CaptureRecorder::default());
    let read = ReadTool::new(
        FsSandboxConfig::new(temp.path()).with_local_image_snapshot_recorder(
            Arc::clone(&recorder) as Arc<dyn LocalImageSnapshotRecorder>
        ),
    )
    .expect("初始化 ReadTool 失败");

    let mut call = make_call(TOOL_READ, json!({ "path": "shot.png" }));
    call.tool_use_id = "tu_read_v1".into();
    let out = read
        .execute(call, CancelToken::default(), ToolProgress::noop())
        .await
        .expect("read 不应返回 CoreError");
    assert!(!out.is_error, "合法 PNG 应读取成功");

    // 读取完成后立即覆写与删除磁盘原件，验证已捕获快照保留 read 当时内容
    fs::write(&img_path, minimal_png_header(64, 64)).expect("覆写 v2 失败");
    fs::remove_file(&img_path).expect("删除文件失败");

    let ref_path = out
        .content
        .iter()
        .find_map(|item| match item {
            ToolResultContent::ImageRef(ToolImageRef::LocalFile { path, .. }) => Some(path.clone()),
            _ => None,
        })
        .expect("应返回 LocalFile 引用");

    let captured = recorder.captured.lock().unwrap();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].tool_use_id, "tu_read_v1");
    assert_eq!(captured[0].canonical_path, ref_path);
    assert_eq!(captured[0].display_path, "shot.png");
    assert_eq!(captured[0].format, ImageFormat::Png);
    assert_eq!((captured[0].width, captured[0].height), (32, 24));
    assert_eq!(captured[0].bytes, v1_bytes);
}
