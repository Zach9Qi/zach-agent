//! 沙箱路径校验与 256 KiB 有界 UTF-8 读取原语（供资产发现与技能工具复用）。

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::ignore_cleanup_err;
use workspace_sandbox::{
    PathCheckOutcome, WorkspacePathValidator, ensure_safe_directory, is_symlink_or_reparse_link,
    paths_equivalent, strip_display_path,
};

use crate::types::{
    MAX_ASSET_FILE_READ_BYTES, PromptAssetError, PromptDiagnostic, PromptDiagnosticKind,
};

const MAX_TEMP_ATTEMPTS: usize = 64;
static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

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

/// 确保本地资产目录存在且所有祖先均为非链接真实目录（阻止符号链接与目录联接）。
pub(crate) fn ensure_safe_asset_dir(dir: &Path) -> Result<PathBuf, PromptAssetError> {
    ensure_safe_directory(dir).map_err(|reason| {
        if reason.contains("符号链接")
            || reason.contains("目录联接")
            || reason.contains("路径漂移")
            || reason.contains("穿越")
            || reason.contains("不是目录")
            || reason.contains("不是真实目录")
        {
            PromptAssetError::SecurityViolation(reason)
        } else if reason.contains("相对路径") || reason.contains("空") || reason.contains("非法")
        {
            PromptAssetError::InvalidInput(reason)
        } else {
            PromptAssetError::Io(reason)
        }
    })
}

/// 只读核验配置根目录及可选子目录链（缺失时返回 `Ok(None)`，绝不创建空目录）。
pub(crate) fn verify_existing_dir_no_create(
    base: &Path,
    subdirs: &[&str],
) -> Result<Option<PathBuf>, PromptAssetError> {
    match fs::symlink_metadata(base) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(PromptAssetError::Io(format!(
                "读取配置目录 `{}` 元数据失败：{err}",
                strip_display_path(base).display()
            )));
        }
        Ok(meta) if is_symlink_or_reparse_link(base, &meta) || !meta.is_dir() => {
            return Err(PromptAssetError::SecurityViolation(format!(
                "配置根目录 `{}` 为符号链接或非目录，已拒绝访问",
                strip_display_path(base).display()
            )));
        }
        Ok(_) => {}
    }
    let mut cur = ensure_safe_asset_dir(base)?;
    for sub in subdirs {
        let next = cur.join(sub);
        match fs::symlink_metadata(&next) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(PromptAssetError::Io(format!(
                    "读取资产子目录 `{sub}` 元数据失败：{err}"
                )));
            }
            Ok(meta) if is_symlink_or_reparse_link(&next, &meta) || !meta.is_dir() => {
                return Err(PromptAssetError::SecurityViolation(format!(
                    "资产子目录 `{sub}` 为符号链接或非目录，已拒绝访问"
                )));
            }
            Ok(_) => {
                let canon = fs::canonicalize(&next).map_err(|err| {
                    PromptAssetError::Io(format!("规范化资产子目录 `{sub}` 失败：{err}"))
                })?;
                if !canon
                    .parent()
                    .is_some_and(|parent| paths_equivalent(parent, &cur))
                {
                    return Err(PromptAssetError::SecurityViolation(format!(
                        "资产子目录 `{sub}` 发生路径漂移，已拒绝访问"
                    )));
                }
                cur = strip_display_path(&canon);
            }
        }
    }
    Ok(Some(cur))
}

/// 校验目标路径（若已存在）必须为非符号链接的常规文件；缺失时返回 `Ok(false)`。
pub(crate) fn probe_regular_non_link(path: &Path, label: &str) -> Result<bool, PromptAssetError> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(PromptAssetError::Io(format!(
            "读取 `{label}` 元数据失败：{err}"
        ))),
        Ok(meta) => {
            if is_symlink_or_reparse_link(path, &meta) || !meta.is_file() {
                return Err(PromptAssetError::SecurityViolation(format!(
                    "资产文件 `{label}` 为符号链接或非常规文件，已拒绝访问"
                )));
            }
            Ok(true)
        }
    }
}

/// 删除经非链接常规文件校验的单个文件；缺失时返回 `Ok(false)`。
pub(crate) fn remove_checked_file(path: &Path, label: &str) -> Result<bool, PromptAssetError> {
    if !probe_regular_non_link(path, label)? {
        return Ok(false);
    }
    fs::remove_file(path)
        .map_err(|err| PromptAssetError::Io(format!("删除 `{label}` 失败：{err}")))?;
    Ok(true)
}

/// 严格 256 KiB 有界读取 UTF-8 资产（超出上限返回 `LimitExceeded`，防止截断写回破坏原文）。
pub(crate) fn read_checked_utf8(path: &Path, rel_path: &str) -> Result<String, PromptAssetError> {
    let mut diags = Vec::new();
    let text = read_bounded_utf8(path, rel_path, &mut diags);
    if let Some(capped) = diags
        .iter()
        .find(|d| d.kind == PromptDiagnosticKind::FileReadCapped)
    {
        return Err(PromptAssetError::LimitExceeded(capped.message.clone()));
    }
    text.ok_or_else(|| {
        let msg = diags
            .first()
            .map_or_else(|| format!("读取 `{rel_path}` 失败"), |d| d.message.clone());
        PromptAssetError::Io(msg)
    })
}

/// 递归扫描目录树，拒绝任何内部符号链接/重解析点。
pub(crate) fn verify_tree_contains_no_links(root: &Path) -> Result<(), PromptAssetError> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|err| PromptAssetError::Io(format!("枚举目录内容失败：{err}")))?;
        for entry in entries {
            let item =
                entry.map_err(|err| PromptAssetError::Io(format!("读取目录条目失败：{err}")))?;
            let path = item.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|err| PromptAssetError::Io(format!("检查条目元数据失败：{err}")))?;
            if is_symlink_or_reparse_link(&path, &meta) {
                return Err(PromptAssetError::SecurityViolation(format!(
                    "目录内包含符号链接或重解析点 `{}`，已拒绝操作",
                    strip_display_path(&path).display()
                )));
            }
            if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    Ok(())
}

/// 同目录唯一临时文件 + `sync_all` + 关闭句柄 + 原子 `rename` 写入。
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), PromptAssetError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| PromptAssetError::Io("目标文件路径缺少父目录".to_owned()))?;
    #[cfg(unix)]
    let existing_perms = fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)
        .map(|m| m.permissions());

    let (tmp_path, mut tmp_file) = create_unique_temp_file(parent)?;
    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(bytes)?;
        #[cfg(unix)]
        if let Some(perms) = existing_perms {
            tmp_file.set_permissions(perms)?;
        }
        tmp_file.sync_all()?;
        Ok(())
    })();
    drop(tmp_file);
    if let Err(err) = write_res {
        ignore_cleanup_err(fs::remove_file(&tmp_path));
        return Err(PromptAssetError::Io(format!("写入临时文件失败：{err}")));
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        ignore_cleanup_err(fs::remove_file(&tmp_path));
        return Err(PromptAssetError::Io(format!("原子替换目标文件失败：{err}")));
    }
    Ok(())
}

fn create_unique_temp_file(parent: &Path) -> Result<(PathBuf, File), PromptAssetError> {
    let pid = std::process::id();
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".zach-asset.tmp.{pid}.{seq}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        opts.mode(0o600);
        match opts.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(PromptAssetError::Io(format!("创建临时文件失败：{err}")));
            }
        }
    }
    Err(PromptAssetError::Io("创建临时文件重试次数超限".to_owned()))
}
