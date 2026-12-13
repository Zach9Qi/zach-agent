//! 宿主受控本地图片安全读取入口：供原生选图框与窗口拖放共用的路径安全、魔数与限额校验。

use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use agent_core::{
    AttachmentCleanupReport, ImageFormat, MAX_IMAGES_PER_MESSAGE, MAX_TOTAL_ATTACHMENT_BYTES,
    MAX_USER_IMAGE_BYTES, NewAttachment, inspect_image_bytes, now_unix_ms,
};
use sha2::{Digest, Sha256};
use workspace_sandbox::{
    find_denied_path_pattern, is_symlink_or_reparse_link, strip_display_path,
    validate_path_without_workspace,
};

use crate::dto::{IpcError, PickedImageFileDto, PickedImageFilesDto, to_ipc_error};

use super::ChatRuntime;

impl ChatRuntime {
    /// 依据 `500 MiB` 配额上限与运行中会话集合执行一次 LRU 与孤儿/临时文件清扫。
    pub async fn cleanup_attachments_now(&self) -> Result<AttachmentCleanupReport, IpcError> {
        let running_ids = self.sessions.active_session_ids();
        self.sessions
            .storage()
            .cleanup_attachments(MAX_TOTAL_ATTACHMENT_BYTES, &running_ids)
            .await
            .map_err(|err| to_ipc_error(&err))
    }

    /// 使用当前 `policy.protected_paths` 安全读入本地图片、按 20 MiB/魔数校验并预暂存落盘。
    pub async fn intake_image_files(
        &self,
        paths: &[PathBuf],
        max_count: Option<u32>,
    ) -> Result<PickedImageFilesDto, IpcError> {
        let cap = match max_count {
            None => MAX_IMAGES_PER_MESSAGE,
            Some(0) => return Err(IpcError::invalid_input("maxCount 必须至少为 1")),
            Some(n) => usize::try_from(n)
                .unwrap_or(MAX_IMAGES_PER_MESSAGE)
                .min(MAX_IMAGES_PER_MESSAGE),
        };
        let protected_paths = self.config.policy_snapshot().protected_paths;
        let owned_paths = paths.to_vec();
        let (attachments, rejected_count, errors) = tokio::task::spawn_blocking(move || {
            read_safe_image_pathbufs(&owned_paths, &protected_paths, cap)
        })
        .await
        .map_err(|err| IpcError::internal_error(format!("图片安全读取任务失败：{err}")))?;

        let mut files = Vec::with_capacity(attachments.len());
        let staged_at_ms = now_unix_ms();
        for attachment in attachments {
            let rec = self
                .sessions
                .storage()
                .stage_attachment_blob(attachment, staged_at_ms)
                .await
                .map_err(|err| to_ipc_error(&err))?;
            files.push(PickedImageFileDto {
                sha256: rec.sha256,
                media_type: rec.media_type,
                width: rec.width,
                height: rec.height,
                byte_size: rec.byte_size,
            });
        }
        Ok(PickedImageFilesDto {
            files,
            rejected_count,
            errors,
        })
    }
}

struct ReadSafeImageBatch {
    files: Vec<PickedImageFileDto>,
    rejected_count: u32,
    errors: Vec<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0F)]));
    }
    out
}

fn read_safe_image_pathbufs(
    paths: &[PathBuf],
    protected_paths: &[String],
    max_count: usize,
) -> (Vec<NewAttachment>, u32, Vec<String>) {
    let cap = if max_count == 0 {
        MAX_IMAGES_PER_MESSAGE
    } else {
        max_count.min(MAX_IMAGES_PER_MESSAGE)
    };
    let mut attachments = Vec::new();
    let mut rejected_count: u32 = 0;
    let mut errors = Vec::new();

    for path in paths {
        if attachments.len() >= cap {
            rejected_count = rejected_count.saturating_add(1);
            continue;
        }
        let Some(raw) = path.to_str() else {
            rejected_count = rejected_count.saturating_add(1);
            errors.push("图片路径包含无效 UTF-8 字符".to_owned());
            continue;
        };
        match read_single_safe_image_raw(raw, protected_paths) {
            Ok((attachment, _dto)) => attachments.push(attachment),
            Err(reason) => {
                rejected_count = rejected_count.saturating_add(1);
                errors.push(reason);
            }
        }
    }
    (attachments, rejected_count, errors)
}

fn read_safe_image_paths_sync(
    paths: &[String],
    protected_paths: &[String],
    max_count: usize,
) -> ReadSafeImageBatch {
    let cap = if max_count == 0 {
        MAX_IMAGES_PER_MESSAGE
    } else {
        max_count.min(MAX_IMAGES_PER_MESSAGE)
    };
    let mut files = Vec::new();
    let mut rejected_count: u32 = 0;
    let mut errors = Vec::new();

    for raw in paths {
        if files.len() >= cap {
            rejected_count = rejected_count.saturating_add(1);
            continue;
        }
        match read_single_safe_image_raw(raw, protected_paths) {
            Ok((_att, picked)) => files.push(picked),
            Err(reason) => {
                rejected_count = rejected_count.saturating_add(1);
                errors.push(reason);
            }
        }
    }

    ReadSafeImageBatch {
        files,
        rejected_count,
        errors,
    }
}

/// 校验多条本地路径字符串并按单轮上限安全读入受支持光栅图轻量元数据（不含原图 Base64）。
#[must_use]
pub fn intake_image_paths(
    paths: &[String],
    protected_paths: &[String],
    max_count: usize,
) -> PickedImageFilesDto {
    let batch = read_safe_image_paths_sync(paths, protected_paths, max_count);
    PickedImageFilesDto {
        files: batch.files,
        rejected_count: batch.rejected_count,
        errors: batch.errors,
    }
}

/// 校验多条 `PathBuf` 并安全读入；非 UTF-8 路径按拒绝处理。
#[must_use]
pub fn intake_image_pathbufs(
    paths: &[PathBuf],
    protected_paths: &[String],
    max_count: usize,
) -> PickedImageFilesDto {
    let mut raw_paths = Vec::with_capacity(paths.len());
    let mut pre_rejected: u32 = 0;
    let mut pre_errors = Vec::new();
    for p in paths {
        match p.to_str() {
            Some(s) => raw_paths.push(s.to_owned()),
            None => {
                pre_rejected = pre_rejected.saturating_add(1);
                pre_errors.push("图片路径包含无效 UTF-8 字符".to_owned());
            }
        }
    }
    let mut res = intake_image_paths(&raw_paths, protected_paths, max_count);
    res.rejected_count = res.rejected_count.saturating_add(pre_rejected);
    if !pre_errors.is_empty() {
        pre_errors.extend(res.errors);
        res.errors = pre_errors;
    }
    res
}

fn strip_verbatim_drive_prefix(raw: &str) -> &str {
    raw.strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
        .unwrap_or(raw)
}

fn has_dot_or_traversal_segment(raw: &str) -> bool {
    raw.split(['/', '\\']).any(|seg| seg == "." || seg == "..")
        || Path::new(raw)
            .components()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
}

fn is_protected_image_path(
    raw_stripped: &str,
    resolved: &Path,
    file_canon: &Path,
    protected_paths: &[String],
) -> bool {
    if protected_paths.is_empty() {
        return false;
    }
    let raw_slash = raw_stripped.replace('\\', "/");
    let resolved_slash = strip_display_path(resolved)
        .to_string_lossy()
        .replace('\\', "/");
    let canon_slash = strip_display_path(file_canon)
        .to_string_lossy()
        .replace('\\', "/");

    find_denied_path_pattern(protected_paths, false, None, &resolved_slash).is_some()
        || find_denied_path_pattern(protected_paths, false, None, &canon_slash).is_some()
        || find_denied_path_pattern(protected_paths, false, None, &raw_slash).is_some()
}

fn read_single_safe_image_raw(
    raw: &str,
    protected_paths: &[String],
) -> Result<(NewAttachment, PickedImageFileDto), String> {
    if raw.trim().is_empty() || raw != raw.trim() {
        return Err("图片路径为空或包含禁止的前导或尾随空白字符".to_owned());
    }
    let raw_stripped = strip_verbatim_drive_prefix(raw);
    if has_dot_or_traversal_segment(raw_stripped) {
        return Err("图片路径包含禁止的目录相对片段（`.` 或 `..`）".to_owned());
    }
    let resolved =
        validate_path_without_workspace(raw).map_err(|_| "图片路径未通过安全校验".to_owned())?;

    let inspect_path = if raw.starts_with("//?/") {
        Path::new(raw_stripped)
    } else {
        Path::new(raw)
    };
    let leaf_meta =
        fs::symlink_metadata(inspect_path).map_err(|_| "无法读取图片文件元数据".to_owned())?;
    if is_symlink_or_reparse_link(inspect_path, &leaf_meta) || leaf_meta.file_type().is_symlink() {
        return Err("拒绝读取符号链接或重解析点指向的图片".to_owned());
    }
    if !leaf_meta.file_type().is_file() {
        return Err("目标路径不是普通文件".to_owned());
    }

    // 单次 canonicalize 展开中间目录（天然兼容 macOS `/var`/`/tmp`），并对真实规范目标复核 `protected_paths`。
    let file_canon =
        fs::canonicalize(inspect_path).map_err(|_| "无法规范化图片文件路径".to_owned())?;
    if is_protected_image_path(raw_stripped, &resolved, &file_canon, protected_paths) {
        return Err("图片路径命中受保护路径规则".to_owned());
    }

    let ext = inspect_path
        .extension()
        .and_then(|s| s.to_str())
        .and_then(ImageFormat::from_extension)
        .ok_or_else(|| "不支持的图片文件扩展名（仅支持 PNG/JPEG/WebP/GIF）".to_owned())?;

    let max_bytes = MAX_USER_IMAGE_BYTES;
    let max_bytes_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if leaf_meta.len() > max_bytes_u64 {
        return Err("图片大小超过 20 MiB 限制".to_owned());
    }

    let file = File::open(&file_canon).map_err(|_| "打开本地图片文件失败".to_owned())?;
    let opened_meta = file
        .metadata()
        .map_err(|_| "校验已打开图片句柄元数据失败".to_owned())?;
    if !opened_meta.file_type().is_file() || opened_meta.len() > max_bytes_u64 {
        return Err("图片大小超过 20 MiB 限制或目标不再是普通文件".to_owned());
    }

    let mut bytes = Vec::with_capacity(
        usize::try_from(opened_meta.len())
            .unwrap_or(0)
            .min(1024 * 1024),
    );
    file.take(max_bytes_u64.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| "读取本地图片内容失败".to_owned())?;
    if bytes.len() > max_bytes {
        return Err("图片大小超过 20 MiB 限制".to_owned());
    }

    let inspected =
        inspect_image_bytes(&bytes).map_err(|_| "图片魔数或像素尺寸校验失败".to_owned())?;
    if inspected.format != ext {
        return Err("图片文件扩展名与实际文件头格式不一致".to_owned());
    }

    let media_type = inspected.format.media_type().to_owned();
    let sha256 = sha256_hex(&bytes);
    let byte_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let dto = PickedImageFileDto {
        sha256,
        media_type: media_type.clone(),
        width: inspected.width,
        height: inspected.height,
        byte_size,
    };
    let attachment = NewAttachment { media_type, bytes };
    Ok((attachment, dto))
}

#[cfg(test)]
mod tests {
    use super::{has_dot_or_traversal_segment, strip_verbatim_drive_prefix};

    #[test]
    fn dot_traversal_and_verbatim_prefix_guards_work() {
        assert!(has_dot_or_traversal_segment("/tmp/link/./pic.png"));
        assert!(has_dot_or_traversal_segment(r"C:\tmp\link\.\pic.png"));
        assert!(has_dot_or_traversal_segment("/tmp/link/../pic.png"));
        assert!(!has_dot_or_traversal_segment("/tmp/link/pic.png"));
        assert_eq!(
            strip_verbatim_drive_prefix("//?/C:/tmp/pic.png"),
            "C:/tmp/pic.png"
        );
        assert_eq!(
            strip_verbatim_drive_prefix(r"\\?\C:\tmp\pic.png"),
            r"C:\tmp\pic.png"
        );
    }
}
