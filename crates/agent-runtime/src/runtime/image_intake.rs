//! 宿主受控本地图片安全读取入口：供原生选图框与窗口拖放共用的路径安全、魔数与限额校验。

use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use agent_core::{
    ImageFormat, MAX_IMAGES_PER_MESSAGE, MAX_RAW_IMAGE_INTAKE_BYTES, inspect_image_bytes,
    sanitize_attachment_filename,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use workspace_sandbox::{
    find_denied_path_pattern, is_symlink_or_reparse_link, strip_display_path,
    strip_windows_verbatim_drive_prefix, validate_path_without_workspace,
};

use crate::dto::{PickedImageFileDto, PickedImageFilesDto};

/// 校验多条本地路径字符串并按单轮上限安全读入受支持光栅图。
#[must_use]
pub fn intake_image_paths(
    paths: &[String],
    protected_paths: &[String],
    max_count: usize,
) -> PickedImageFilesDto {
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
        match read_single_safe_image(raw, protected_paths) {
            Ok(picked) => files.push(picked),
            Err(reason) => {
                rejected_count = rejected_count.saturating_add(1);
                errors.push(reason);
            }
        }
    }

    PickedImageFilesDto {
        files,
        rejected_count,
        errors,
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

fn has_parent_dir_segment(raw: &str) -> bool {
    raw.split(['/', '\\']).any(|seg| seg == "..")
        || Path::new(raw)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
}

fn check_ancestors_no_symlink_or_reparse(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "无法读取图片文件元数据".to_owned())?;
    if is_symlink_or_reparse_link(path, &meta) || meta.file_type().is_symlink() {
        return Err("拒绝读取符号链接或重解析点指向的图片".to_owned());
    }
    if !meta.file_type().is_file() {
        return Err("目标路径不是普通文件".to_owned());
    }

    let mut cursor = path.parent();
    while let Some(dir) = cursor {
        let depth = dir.components().count();
        // 跳过盘符根/`/` 以及 Unix 发行版常见根级别名（`/tmp`、`/var`、`/etc`）本身，拦截一切用户目录与测试目录内软链/联接。
        if depth > 2 {
            let dir_meta =
                fs::symlink_metadata(dir).map_err(|_| "无法校验图片父目录元数据".to_owned())?;
            if is_symlink_or_reparse_link(dir, &dir_meta) || dir_meta.file_type().is_symlink() {
                return Err("拒绝穿越符号链接或目录联接读取图片".to_owned());
            }
        }
        cursor = dir.parent();
    }
    Ok(())
}

fn read_single_safe_image(
    raw: &str,
    protected_paths: &[String],
) -> Result<PickedImageFileDto, String> {
    if has_parent_dir_segment(raw) {
        return Err("图片路径包含禁止的父目录穿越片段 `..`".to_owned());
    }
    let resolved =
        validate_path_without_workspace(raw).map_err(|_| "图片路径未通过安全校验".to_owned())?;

    let raw_stripped = strip_windows_verbatim_drive_prefix(raw.trim());
    let raw_path = Path::new(raw_stripped);
    check_ancestors_no_symlink_or_reparse(raw_path)?;

    let raw_slash = raw_stripped.replace('\\', "/");
    let resolved_slash = strip_display_path(&resolved)
        .to_string_lossy()
        .replace('\\', "/");
    if find_denied_path_pattern(protected_paths, false, None, &resolved_slash).is_some()
        || find_denied_path_pattern(protected_paths, false, None, &raw_slash).is_some()
    {
        return Err("图片路径命中受保护路径规则".to_owned());
    }

    let ext = raw_path
        .extension()
        .and_then(|s| s.to_str())
        .and_then(ImageFormat::from_extension)
        .ok_or_else(|| "不支持的图片文件扩展名（仅支持 PNG/JPEG/WebP/GIF）".to_owned())?;

    let meta = fs::symlink_metadata(raw_path).map_err(|_| "读取图片文件元数据失败".to_owned())?;
    if meta.len() > MAX_RAW_IMAGE_INTAKE_BYTES as u64 {
        return Err("图片大小超过 20 MiB 限制".to_owned());
    }

    let file = File::open(raw_path).map_err(|_| "打开本地图片文件失败".to_owned())?;
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(1024 * 1024));
    file.take(MAX_RAW_IMAGE_INTAKE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "读取本地图片内容失败".to_owned())?;
    if bytes.len() > MAX_RAW_IMAGE_INTAKE_BYTES {
        return Err("图片大小超过 20 MiB 限制".to_owned());
    }

    let inspected =
        inspect_image_bytes(&bytes).map_err(|_| "图片魔数或像素尺寸校验失败".to_owned())?;
    if inspected.format != ext {
        return Err("图片文件扩展名与实际文件头格式不一致".to_owned());
    }
    if inspected.width == 0 || inspected.height == 0 {
        return Err("图片像素尺寸必须大于零".to_owned());
    }

    let raw_name = raw_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let filename = sanitize_attachment_filename(raw_name, inspected.format.extension());
    let byte_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    Ok(PickedImageFileDto {
        filename,
        media_type: inspected.format.media_type().to_owned(),
        width: inspected.width,
        height: inspected.height,
        byte_size,
        base64_data: STANDARD.encode(&bytes),
    })
}
