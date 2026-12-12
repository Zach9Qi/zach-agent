//! 真实文件系统临时目录路径边界、软链接/目录联接与不存在祖先逃逸集成测试。

use std::fs;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Command;

use agent_core::{
    PathArgAccess, PathArgSpec, RiskLevel, SessionAlwaysScope, ToolCallContext, ToolHookDecision,
    ToolPolicyMetadata,
};
use approval_policy::{
    ApprovalPolicyEngine, PathCheckOutcome, PathViolation, PolicyConfig, PolicyEffect, PolicyRule,
    RuleMatcher, WorkspaceBoundary, WorkspacePathValidator,
};
use serde_json::json;
use tempfile::TempDir;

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

fn make_engine_allowing_file_tools(workspace_root: &Path) -> ApprovalPolicyEngine {
    let config = PolicyConfig::new(workspace_root)
        .with_tool_metadata(
            "read_file",
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("path", PathArgAccess::Read)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        )
        .with_tool_metadata(
            "write_file",
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("path", PathArgAccess::Write)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        )
        .with_rule(PolicyRule {
            id: "allow-file-tools".into(),
            effect: PolicyEffect::Allow,
            matcher: RuleMatcher {
                tool_name: Some("*_file".into()),
                workspace_boundary: WorkspaceBoundary::Any,
                path_pattern: None,
                command_pattern: None,
            },
            reason: "测试用宽松文件工具放行规则".into(),
        });
    ApprovalPolicyEngine::new(config).expect("初始化策略引擎应成功")
}

fn call_with_path(tool_name: &str, path: &str) -> ToolCallContext {
    ToolCallContext {
        session_id: "sess_fs".into(),
        step_index: 0,
        tool_use_id: "call_fs".into(),
        tool_name: tool_name.into(),
        arguments: json!({ "path": path }),
    }
}

#[test]
fn workspace_relative_existing_and_nonexistent_paths_are_allowed() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    fs::create_dir_all(workspace.join("src")).expect("创建 src 目录失败");
    fs::write(workspace.join("src").join("main.rs"), "fn main() {}\n").expect("写入样例文件失败");

    let validator = WorkspacePathValidator::new(&workspace, Vec::new()).expect("初始化校验器失败");
    match validator.validate("src/main.rs") {
        PathCheckOutcome::InsideWorkspace {
            relative_path,
            exists,
            ..
        } => {
            assert_eq!(relative_path, "src/main.rs");
            assert!(exists);
        }
        other => panic!("工作区内已存在文件应判定为合法: {other:?}"),
    }

    match validator.validate("new_dir/sub/file.txt") {
        PathCheckOutcome::InsideWorkspace {
            relative_path,
            exists,
            ..
        } => {
            assert_eq!(relative_path, "new_dir/sub/file.txt");
            assert!(!exists);
        }
        other => panic!("工作区内不存在新文件路径应判定为合法: {other:?}"),
    }

    // 工作区内合法 `..` 折返（已存在与不存在目标）均必须返回 InsideWorkspace，绝不误报 Unresolvable
    match validator.validate("src/../src/main.rs") {
        PathCheckOutcome::InsideWorkspace {
            relative_path,
            exists,
            ..
        } => {
            assert_eq!(relative_path, "src/main.rs");
            assert!(exists);
        }
        other => panic!("工作区内合法 `..` 已存在路径应通过: {other:?}"),
    }
    match validator.validate("src/../new_dir/a.txt") {
        PathCheckOutcome::InsideWorkspace {
            relative_path,
            exists,
            ..
        } => {
            assert_eq!(relative_path, "new_dir/a.txt");
            assert!(!exists);
        }
        other => panic!("工作区内合法 `..` 不存在新文件路径应通过: {other:?}"),
    }

    let engine = make_engine_allowing_file_tools(&workspace);
    assert_eq!(
        engine.evaluate_decision(&call_with_path("read_file", "src/main.rs")),
        ToolHookDecision::Allow
    );
    assert_eq!(
        engine.evaluate_decision(&call_with_path("write_file", "new_dir/sub/file.txt")),
        ToolHookDecision::Allow
    );
    assert_eq!(
        engine.evaluate_decision(&call_with_path("read_file", "src/../src/main.rs")),
        ToolHookDecision::Allow
    );
}

#[test]
fn parent_dir_traversal_breaks_tool_allow_rule() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let outside = base.path().join("outside");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&outside).expect("创建 outside 失败");
    fs::write(outside.join("secret.txt"), "top-secret").expect("写入区外文件失败");

    let validator = WorkspacePathValidator::new(&workspace, Vec::new()).expect("初始化校验器失败");
    // 精确断言 `..` 越界产出 OutsideWorkspace（而非 Unresolvable）
    for outside_rel in [
        "../../etc/passwd",
        "../outside/secret.txt",
        "../outside/new_file.txt",
    ] {
        assert!(
            matches!(
                validator.validate(outside_rel),
                PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { .. })
            ),
            "路径 `{outside_rel}` 应精确返回 OutsideWorkspace，实际: {:?}",
            validator.validate(outside_rel)
        );
    }
    assert!(
        matches!(
            validator.validate("nonexistent_dir/../../outside/secret.txt"),
            PathCheckOutcome::Violation(PathViolation::TraversalInNonExistentTail { .. })
        ),
        "经不存在目录穿越应精确返回 TraversalInNonExistentTail，实际: {:?}",
        validator.validate("nonexistent_dir/../../outside/secret.txt")
    );

    let engine = make_engine_allowing_file_tools(&workspace);

    for escape in [
        "../../etc/passwd",
        "../outside/secret.txt",
        "../outside/new_file.txt",
        "nonexistent_dir/../../outside/secret.txt",
    ] {
        let decision = engine.evaluate_decision(&call_with_path("read_file", escape));
        match decision {
            ToolHookDecision::RequireApproval { risk_level, .. } => {
                assert_eq!(
                    risk_level,
                    RiskLevel::High,
                    "越界路径 `{escape}` 应升格为高风险审批"
                );
            }
            ToolHookDecision::Deny { .. } => {}
            ToolHookDecision::Allow => {
                panic!("越界路径 `{escape}` 不得被工具级 Allow 放行");
            }
        }
    }
}

#[test]
fn symlink_or_junction_escape_and_nonexistent_child_under_escape_link_are_blocked() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let outside = base.path().join("outside");
    let inside_real = workspace.join("real_sub");
    fs::create_dir_all(&inside_real).expect("创建区内子目录失败");
    fs::create_dir_all(&outside).expect("创建区外目录失败");
    fs::write(outside.join("secret.txt"), "outside-data").expect("写入区外文件失败");
    fs::write(inside_real.join("ok.txt"), "inside-data").expect("写入区内文件失败");

    let link_out = workspace.join("link_out");
    create_dir_link(&link_out, &outside);

    let link_in = workspace.join("link_in");
    create_dir_link(&link_in, &inside_real);

    let validator = WorkspacePathValidator::new(&workspace, Vec::new()).expect("初始化校验器失败");
    for escaped in [
        "link_out",
        "link_out/secret.txt",
        "link_out/new.txt",
        "link_out/nested/deep/new.txt",
        "link_out/../outside/new_via_parent.txt",
    ] {
        assert!(
            matches!(
                validator.validate(escaped),
                PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { .. })
            ),
            "软链接逃逸路径 `{escaped}` 应精确返回 OutsideWorkspace，实际: {:?}",
            validator.validate(escaped)
        );
    }

    let engine = make_engine_allowing_file_tools(&workspace);

    // 指向工作区内的合法软链接及其下新文件应允许通过
    assert_eq!(
        engine.evaluate_decision(&call_with_path("read_file", "link_in/ok.txt")),
        ToolHookDecision::Allow
    );
    assert_eq!(
        engine.evaluate_decision(&call_with_path("write_file", "link_in/new_inside.txt")),
        ToolHookDecision::Allow
    );

    // 指向工作区外的软链接、其下已存在文件、以及其下尚未创建的新文件均必须击穿 Allow
    for escaped in [
        "link_out",
        "link_out/secret.txt",
        "link_out/new.txt",
        "link_out/nested/deep/new.txt",
        "link_out/../outside/new_via_parent.txt",
    ] {
        let decision = engine.evaluate_decision(&call_with_path("write_file", escaped));
        match decision {
            ToolHookDecision::RequireApproval { risk_level, .. } => {
                assert_eq!(
                    risk_level,
                    RiskLevel::High,
                    "软链接逃逸路径 `{escaped}` 应触发高风险审批"
                );
            }
            ToolHookDecision::Deny { .. } => {}
            ToolHookDecision::Allow => {
                panic!("软链接逃逸路径 `{escaped}` 严禁被放行");
            }
        }
    }
}

#[test]
fn dangling_symlink_and_child_under_dangling_symlink_never_allow() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let scratch = base.path().join("scratch");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&scratch).expect("创建 scratch 失败");

    let dangling = workspace.join("dangling_link");
    create_dangling_link(&dangling, &scratch);

    let validator = WorkspacePathValidator::new(&workspace, Vec::new()).expect("初始化校验器失败");
    assert!(
        matches!(
            validator.validate("dangling_link"),
            PathCheckOutcome::Violation(PathViolation::DanglingSymlink { .. })
        ),
        "直接访问悬空软链接应判定为 DanglingSymlink，实际: {:?}",
        validator.validate("dangling_link")
    );
    assert!(
        matches!(
            validator.validate("dangling_link/new.txt"),
            PathCheckOutcome::Violation(PathViolation::DanglingSymlink { .. })
        ),
        "经由悬空软链接拼接不存在子文件也应判定为 DanglingSymlink，实际: {:?}",
        validator.validate("dangling_link/new.txt")
    );

    let engine = make_engine_allowing_file_tools(&workspace);
    for candidate in ["dangling_link", "dangling_link/new.txt"] {
        let decision = engine.evaluate_decision(&call_with_path("write_file", candidate));
        assert!(
            matches!(
                decision,
                ToolHookDecision::RequireApproval {
                    risk_level: RiskLevel::High,
                    ..
                } | ToolHookDecision::Deny { .. }
            ),
            "悬空软链接 `{candidate}` 不得放行，实际: {decision:?}"
        );
    }
}

#[test]
fn extra_allowed_roots_permit_authorized_external_dir_only() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("workspace");
    let extra = base.path().join("extra_docs");
    let forbidden = base.path().join("forbidden");
    fs::create_dir_all(&workspace).expect("创建 workspace 失败");
    fs::create_dir_all(&extra).expect("创建 extra 失败");
    fs::create_dir_all(&forbidden).expect("创建 forbidden 失败");
    fs::write(extra.join("note.md"), "hello").expect("写入 extra 文件失败");
    fs::write(forbidden.join("priv.key"), "secret").expect("写入 forbidden 文件失败");

    let validator =
        WorkspacePathValidator::new(&workspace, vec![extra.clone()]).expect("初始化校验器失败");

    let extra_file = extra.join("note.md");
    assert!(matches!(
        validator.validate(&extra_file.to_string_lossy()),
        PathCheckOutcome::InsideWorkspace { exists: true, .. }
    ));

    let extra_new = extra.join("sub").join("new.md");
    assert!(matches!(
        validator.validate(&extra_new.to_string_lossy()),
        PathCheckOutcome::InsideWorkspace { exists: false, .. }
    ));

    let forbidden_file = forbidden.join("priv.key");
    assert!(matches!(
        validator.validate(&forbidden_file.to_string_lossy()),
        PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { .. })
    ));
}

#[cfg(windows)]
#[test]
fn windows_real_filesystem_verbatim_prefix_and_case_insensitive_match() {
    let base = TempDir::new().expect("创建临时根失败");
    let workspace = base.path().join("MyWorkSpace");
    fs::create_dir_all(workspace.join("SubDir")).expect("创建子目录失败");
    let target_file = workspace.join("SubDir").join("Note.txt");
    fs::write(&target_file, "ok").expect("写入文件失败");

    let validator = WorkspacePathValidator::new(&workspace, Vec::new()).expect("初始化校验器失败");
    let canon = fs::canonicalize(&target_file).expect("canonicalize 应成功");
    let canon_str = canon.to_string_lossy().into_owned();

    // 带 \\?\ 逐字前缀的真实路径应通过
    let verbatim = if canon_str.starts_with(r"\\?\") {
        canon_str.clone()
    } else {
        format!(r"\\?\{canon_str}")
    };
    assert!(
        matches!(
            validator.validate(&verbatim),
            PathCheckOutcome::InsideWorkspace { exists: true, .. }
        ),
        "Windows 逐字长路径前缀应被规范化放行: {verbatim}"
    );

    // 翻转 ASCII 大小写的路径（含不存在的新文件）也应通过
    let stripped = canon_str.strip_prefix(r"\\?\").unwrap_or(&canon_str);
    let flipped: String = stripped
        .chars()
        .map(|ch| {
            if ch.is_ascii_lowercase() {
                ch.to_ascii_uppercase()
            } else if ch.is_ascii_uppercase() {
                ch.to_ascii_lowercase()
            } else {
                ch
            }
        })
        .collect();
    assert!(
        matches!(
            validator.validate(&flipped),
            PathCheckOutcome::InsideWorkspace { exists: true, .. }
        ),
        "Windows 大小写差异路径应匹配工作区: {flipped}"
    );

    let flipped_new = PathBuf::from(flipped)
        .parent()
        .expect("应存在父目录")
        .join("FutureFile.txt");
    assert!(
        matches!(
            validator.validate(&flipped_new.to_string_lossy()),
            PathCheckOutcome::InsideWorkspace { exists: false, .. }
        ),
        "Windows 大小写差异下不存在新文件应匹配工作区: {}",
        flipped_new.display()
    );

    // 验证 Windows `\\?\` 逐字长路径前缀与 `..` 组合（已存在及不存在目标）均正确解析，绝不误报 Unresolvable
    let ws_canon = fs::canonicalize(&workspace).expect("workspace canonicalize 应成功");
    let ws_canon_str = ws_canon.to_string_lossy();
    let ws_verbatim = if ws_canon_str.starts_with(r"\\?\") {
        ws_canon_str.into_owned()
    } else {
        format!(r"\\?\{ws_canon_str}")
    };
    let verbatim_with_dotdot_existing = format!(r"{ws_verbatim}\SubDir\..\SubDir\Note.txt");
    assert!(
        matches!(
            validator.validate(&verbatim_with_dotdot_existing),
            PathCheckOutcome::InsideWorkspace { exists: true, .. }
        ),
        "Windows 逐字前缀含合法 `..` 已存在路径应通过: {verbatim_with_dotdot_existing}"
    );
    let verbatim_with_dotdot_new = format!(r"{ws_verbatim}\SubDir\..\FutureDir\New.txt");
    assert!(
        matches!(
            validator.validate(&verbatim_with_dotdot_new),
            PathCheckOutcome::InsideWorkspace { exists: false, .. }
        ),
        "Windows 逐字前缀含合法 `..` 不存在路径应通过: {verbatim_with_dotdot_new}"
    );
    let verbatim_escape = format!(r"{ws_verbatim}\..\outside_win.txt");
    assert!(
        matches!(
            validator.validate(&verbatim_escape),
            PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { .. })
        ),
        "Windows 逐字前缀含越界 `..` 应精确返回 OutsideWorkspace: {verbatim_escape}"
    );
}
