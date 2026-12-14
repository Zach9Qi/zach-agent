//! 沙箱路径校验与 256 KiB 有界 UTF-8 读取原语（供资产发现与技能工具复用）。

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use workspace_sandbox::{PathCheckOutcome, WorkspacePathValidator, strip_display_path};

use crate::types::{MAX_ASSET_FILE_READ_BYTES, PromptDiagnostic, PromptDiagnosticKind};

/// 以 `MAX_ASSET_FILE_READ_BYTES`（256 KiB）为物理读取上限读取 UTF-8 文件，防止超大文件耗尽内存。
pub fn read_bounded_utf8(
    resolved_path: &Path,
    display_path: &str,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> Option<String> {
    let file = match File::open(resolved_path) {
        Ok(f) => f,
        Err(err) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::AssetReadError,
                format!("打开资产文件 `{display_path}` 失败：{err}"),
                Some(display_path.to_owned()),
            ));
            return None;
        }
    };

    let meta = file.metadata().ok();
    if let Some(m) = meta.as_ref()
        && !m.is_file()
    {
        return None;
    }
    let physical_len = meta.as_ref().map(|m| m.len());
    let reserve_hint = physical_len.map_or(0, |len| {
        usize::try_from(len)
            .unwrap_or(MAX_ASSET_FILE_READ_BYTES)
            .min(MAX_ASSET_FILE_READ_BYTES)
    });

    let mut buf = Vec::with_capacity(reserve_hint);
    let read_cap = u64::try_from(MAX_ASSET_FILE_READ_BYTES).unwrap_or(u64::MAX) + 1;
    if let Err(err) = file.take(read_cap).read_to_end(&mut buf) {
        diagnostics.push(PromptDiagnostic::warning(
            PromptDiagnosticKind::AssetReadError,
            format!("读取资产文件 `{display_path}` 失败：{err}"),
            Some(display_path.to_owned()),
        ));
        return None;
    }

    if buf.len() > MAX_ASSET_FILE_READ_BYTES {
        return decode_capped_utf8(
            &buf[..MAX_ASSET_FILE_READ_BYTES],
            physical_len
                .unwrap_or(0)
                .max(u64::try_from(buf.len()).unwrap_or(u64::MAX)),
            display_path,
            diagnostics,
        );
    }

    match String::from_utf8(buf) {
        Ok(text) => Some(text),
        Err(err) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::AssetReadError,
                format!("资产文件 `{display_path}` 包含无效 UTF-8 字节：{err}"),
                Some(display_path.to_owned()),
            ));
            None
        }
    }
}

fn decode_capped_utf8(
    slice: &[u8],
    original_bytes: u64,
    display_path: &str,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> Option<String> {
    let text = match std::str::from_utf8(slice) {
        Ok(s) => s.to_owned(),
        Err(err) if err.error_len().is_none() => {
            let valid = &slice[..err.valid_up_to()];
            std::str::from_utf8(valid).ok()?.to_owned()
        }
        Err(err) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::AssetReadError,
                format!("资产文件 `{display_path}` 包含无效 UTF-8 字节：{err}"),
                Some(display_path.to_owned()),
            ));
            return None;
        }
    };
    let kept_bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
    diagnostics.push(PromptDiagnostic::truncation(
        PromptDiagnosticKind::FileReadCapped,
        format!(
            "资产文件 `{display_path}` 超出 256 KiB 物理读取上限，已在受限读取器内截断（原 {original_bytes} 字节，保留 {kept_bytes} 字节）"
        ),
        display_path,
        original_bytes,
        kept_bytes,
    ));
    Some(text)
}

/// 初始化资产根目录路径校验器；根目录不存在时静默返回 `None`。
pub(crate) fn init_validator(
    root: &Path,
    scope_label: &str,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> Option<WorkspacePathValidator> {
    match fs::symlink_metadata(root) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::AssetReadError,
                format!(
                    "访问{scope_label}根目录 `{}` 失败：{err}",
                    strip_display_path(root).display()
                ),
                None,
            ));
            return None;
        }
    }
    match WorkspacePathValidator::new(root, Vec::new()) {
        Ok(v) => Some(v),
        Err(err) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::AssetReadError,
                format!("校验{scope_label}根目录失败：{err}"),
                None,
            ));
            None
        }
    }
}

/// 校验单个相对路径文件是否落在根边界内且为真实常规文件。
pub(crate) fn validate_existing_file(
    validator: &WorkspacePathValidator,
    rel_path: &str,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> Option<PathBuf> {
    match validator.validate(rel_path) {
        PathCheckOutcome::InsideWorkspace {
            resolved_path,
            exists: true,
            ..
        } => match fs::metadata(&resolved_path) {
            Ok(meta) if meta.is_file() => Some(resolved_path),
            Ok(_) => None,
            Err(err) => {
                diagnostics.push(PromptDiagnostic::warning(
                    PromptDiagnosticKind::AssetReadError,
                    format!("读取文件元数据 `{rel_path}` 失败：{err}"),
                    Some(rel_path.to_owned()),
                ));
                None
            }
        },
        PathCheckOutcome::InsideWorkspace { exists: false, .. } => None,
        PathCheckOutcome::Violation(violation) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::PathEscapeBlocked,
                format!(
                    "已拦截越界或非法资产路径 `{rel_path}`：{}",
                    violation.reason()
                ),
                Some(rel_path.to_owned()),
            ));
            None
        }
    }
}

/// 按字典序枚举目录下所有 `.md` 文件并逐一执行防逃逸校验。
pub(crate) fn scan_markdown_entries(
    validator: &WorkspacePathValidator,
    dir_rel: &str,
    diagnostics: &mut Vec<PromptDiagnostic>,
) -> Vec<(String, PathBuf)> {
    let dir_path = match validator.validate(dir_rel) {
        PathCheckOutcome::InsideWorkspace {
            resolved_path,
            exists: true,
            ..
        } => resolved_path,
        PathCheckOutcome::InsideWorkspace { exists: false, .. } => return Vec::new(),
        PathCheckOutcome::Violation(violation) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::PathEscapeBlocked,
                format!(
                    "已拦截越界或非法资产目录 `{dir_rel}`：{}",
                    violation.reason()
                ),
                Some(dir_rel.to_owned()),
            ));
            return Vec::new();
        }
    };
    if !dir_path.is_dir() {
        return Vec::new();
    }

    let entries = match fs::read_dir(&dir_path) {
        Ok(rd) => rd,
        Err(err) => {
            diagnostics.push(PromptDiagnostic::warning(
                PromptDiagnosticKind::AssetReadError,
                format!("枚举目录 `{dir_rel}` 失败：{err}"),
                Some(dir_rel.to_owned()),
            ));
            return Vec::new();
        }
    };

    let mut rel_candidates = Vec::new();
    for entry in entries {
        let Ok(item) = entry else { continue };
        let name_os = item.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            rel_candidates.push(format!("{dir_rel}/{name}"));
        }
    }
    rel_candidates.sort();

    rel_candidates
        .into_iter()
        .filter_map(|rel| {
            validate_existing_file(validator, &rel, diagnostics).map(|path| (rel, path))
        })
        .collect()
}
