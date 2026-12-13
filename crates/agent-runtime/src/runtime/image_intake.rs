//! 宿主受控本地图片安全读取入口：供原生选图框与窗口拖放共用的路径安全、魔数与限额校验。

use std::ffi::OsString;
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
    find_denied_path_pattern, is_symlink_or_reparse_link, paths_equivalent, strip_display_path,
    validate_path_without_workspace,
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

fn parse_absolute_image_components(
    path: &Path,
) -> Result<(PathBuf, Vec<OsString>, OsString), String> {
    let mut root_base = PathBuf::new();
    let mut segments = Vec::new();
    let mut seen_normal = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) if !seen_normal => root_base.push(p.as_os_str()),
            Component::RootDir if !seen_normal => root_base.push(comp.as_os_str()),
            Component::Normal(seg) => {
                seen_normal = true;
                segments.push(seg.to_os_string());
            }
            _ => return Err("图片路径包含非法相对或前缀分量".to_owned()),
        }
    }
    if root_base.as_os_str().is_empty() {
        return Err("图片路径缺少有效根目录前缀".to_owned());
    }
    let Some((file_seg, parent_segs)) = segments.split_last() else {
        return Err("图片路径缺少文件名".to_owned());
    };
    Ok((root_base, parent_segs.to_vec(), file_seg.clone()))
}

fn is_allowed_macos_root_alias_pair(candidate: &Path, canon: &Path) -> bool {
    cfg!(target_os = "macos")
        && matches!(
            (candidate.to_str(), canon.to_str()),
            (Some("/var"), Some("/private/var"))
                | (Some("/tmp"), Some("/private/tmp"))
                | (Some("/etc"), Some("/private/etc"))
        )
}

fn is_allowed_platform_root_symlink(candidate: &Path) -> bool {
    if !cfg!(target_os = "macos") || !matches!(candidate.to_str(), Some("/var" | "/tmp" | "/etc")) {
        return false;
    }
    fs::canonicalize(candidate)
        .is_ok_and(|canon| is_allowed_macos_root_alias_pair(candidate, &canon))
}

fn verify_child_dir_no_drift(
    parent_canon: &Path,
    candidate: &Path,
    allow_root_alias: bool,
) -> Result<PathBuf, String> {
    let meta =
        fs::symlink_metadata(candidate).map_err(|_| "无法校验图片父目录元数据".to_owned())?;
    if is_symlink_or_reparse_link(candidate, &meta) || meta.file_type().is_symlink() {
        if allow_root_alias && is_allowed_platform_root_symlink(candidate) {
            return fs::canonicalize(candidate).map_err(|_| "无法规范化系统根目录路径".to_owned());
        }
        return Err("拒绝穿越符号链接或目录联接读取图片".to_owned());
    }
    if !meta.file_type().is_dir() {
        return Err("图片路径祖先不是真实目录".to_owned());
    }
    let step_canon = fs::canonicalize(candidate).map_err(|_| "无法规范化图片父目录".to_owned())?;
    if paths_equivalent(&step_canon, candidate) {
        return Ok(step_canon);
    }

    #[cfg(any(windows, target_os = "macos"))]
    {
        let same_parent = step_canon
            .parent()
            .is_some_and(|parent| paths_equivalent(parent, parent_canon));
        if same_parent {
            let recheck = fs::symlink_metadata(candidate)
                .map_err(|_| "复核图片父目录元数据失败".to_owned())?;
            if !is_symlink_or_reparse_link(candidate, &recheck)
                && !recheck.file_type().is_symlink()
                && recheck.file_type().is_dir()
            {
                return Ok(step_canon);
            }
        }
    }

    let _ = parent_canon;
    Err("图片父目录发生链接偏移或路径漂移，已拒绝".to_owned())
}

fn resolve_verified_image_target(raw: &str) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    if raw != raw.trim() {
        return Err("图片路径包含禁止的前导或尾随空白字符".to_owned());
    }
    let resolved =
        validate_path_without_workspace(raw).map_err(|_| "图片路径未通过安全校验".to_owned())?;

    let raw_stripped = strip_verbatim_drive_prefix(raw);
    if has_dot_or_traversal_segment(raw_stripped) {
        return Err("图片路径包含禁止的目录相对片段（`.` 或 `..`）".to_owned());
    }
    let (root_base, parent_segs, file_seg) =
        parse_absolute_image_components(Path::new(raw_stripped))?;

    let mut cur = fs::canonicalize(&root_base).map_err(|_| "无法规范化图片根目录".to_owned())?;
    if !cur.is_dir() {
        return Err("图片根目录不是有效目录".to_owned());
    }
    for (idx, seg) in parent_segs.iter().enumerate() {
        let candidate = cur.join(seg);
        cur = verify_child_dir_no_drift(&cur, &candidate, idx == 0)?;
    }

    let file_candidate = cur.join(file_seg);
    let file_meta =
        fs::symlink_metadata(&file_candidate).map_err(|_| "无法读取图片文件元数据".to_owned())?;
    if is_symlink_or_reparse_link(&file_candidate, &file_meta) || file_meta.file_type().is_symlink()
    {
        return Err("拒绝读取符号链接或重解析点指向的图片".to_owned());
    }
    if !file_meta.file_type().is_file() {
        return Err("目标路径不是普通文件".to_owned());
    }
    let file_canon =
        fs::canonicalize(&file_candidate).map_err(|_| "无法规范化图片文件路径".to_owned())?;
    if !paths_equivalent(&file_canon, &file_candidate) {
        #[cfg(any(windows, target_os = "macos"))]
        let allowed_8_3_or_case = file_canon
            .parent()
            .is_some_and(|parent| paths_equivalent(parent, &cur))
            && !is_symlink_or_reparse_link(&file_candidate, &file_meta);
        #[cfg(not(any(windows, target_os = "macos")))]
        let allowed_8_3_or_case = false;
        if !allowed_8_3_or_case {
            return Err("图片文件发生链接偏移，已拒绝".to_owned());
        }
    }
    if !paths_equivalent(&file_canon, &resolved) {
        return Err("图片路径在校验期间发生漂移，已拒绝".to_owned());
    }
    Ok((resolved, file_candidate, file_canon))
}

/// 经路径安全、受保护规则、大小限制与二进制魔数校验后的只读本地图片载荷。
pub(crate) struct SafeReadImageBytes {
    pub(crate) canonical_path: PathBuf,
    pub(crate) format: ImageFormat,
    pub(crate) filename: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) byte_size: u64,
}

fn format_byte_limit_label(max_bytes: usize) -> String {
    if max_bytes >= 1024 * 1024 && max_bytes.is_multiple_of(1024 * 1024) {
        format!("{} MiB", max_bytes / (1024 * 1024))
    } else {
        format!("{max_bytes} B")
    }
}

/// 把工具记录的工作区相对展示路径规范为 `/` 分隔的相对路径；绝对路径或含空/`.`/`..` 片段时返回 `None`。
///
/// 只在 Windows 上把 `\` 视作分隔符并拒绝 `:`（盘符与 NTFS 备用数据流）；Unix 上 `:` 与 `\` 是合法文件名字符，
/// 必须原样参与相对规则匹配，否则含这类字符的受保护路径会在工作区切换后漏检。
fn normalize_workspace_relative_hint(hint: &str) -> Option<String> {
    if hint.is_empty() || Path::new(hint).is_absolute() {
        return None;
    }
    let slash = if cfg!(windows) {
        hint.replace('\\', "/")
    } else {
        hint.to_owned()
    };
    if slash.starts_with('/')
        || (cfg!(windows) && slash.contains(':'))
        || slash
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    Some(slash)
}

fn check_protected_image_path(
    raw: &str,
    resolved: &Path,
    file_canon: &Path,
    protected_paths: &[String],
    workspace_root: Option<&Path>,
    display_rel_hint: Option<&str>,
) -> Result<(), String> {
    let raw_slash = strip_verbatim_drive_prefix(raw).replace('\\', "/");
    let resolved_slash = strip_display_path(resolved)
        .to_string_lossy()
        .replace('\\', "/");
    let canon_slash = strip_display_path(file_canon)
        .to_string_lossy()
        .replace('\\', "/");

    let rel_slash = workspace_root.and_then(|ws_root| {
        let ws_canon = fs::canonicalize(ws_root).unwrap_or_else(|_| ws_root.to_path_buf());
        let ws_stripped = strip_display_path(&ws_canon);
        let file_stripped = strip_display_path(file_canon);
        file_stripped
            .strip_prefix(&ws_stripped)
            .or_else(|_| file_stripped.strip_prefix(strip_display_path(ws_root)))
            .ok()
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
    });

    let blocked_outside = find_denied_path_pattern(protected_paths, false, None, &resolved_slash)
        .is_some()
        || find_denied_path_pattern(protected_paths, false, None, &canon_slash).is_some()
        || find_denied_path_pattern(protected_paths, false, None, &raw_slash).is_some();
    let blocked_inside = rel_slash.as_deref().is_some_and(|rel| {
        find_denied_path_pattern(protected_paths, true, Some(rel), &canon_slash).is_some()
    });
    // 工具读图时记录的工作区相对展示路径只用于追加拦截（fail-closed）：会话工作区已切换、
    // 规范路径无法回推相对路径时，仍按读图时刻的工作区内语义复核相对通配规则。
    let blocked_by_hint = display_rel_hint
        .and_then(normalize_workspace_relative_hint)
        .is_some_and(|rel| {
            find_denied_path_pattern(protected_paths, true, Some(&rel), &canon_slash).is_some()
        });
    if blocked_outside || blocked_inside || blocked_by_hint {
        return Err("图片路径命中受保护路径规则".to_owned());
    }
    Ok(())
}

/// 仅基于规范路径与工作区相对展示路径复核 `protected_paths`（不触碰磁盘原件，供同轮内存快照复用）。
pub(crate) fn verify_protected_image_path_only(
    raw: &str,
    file_canon: &Path,
    protected_paths: &[String],
    workspace_root: Option<&Path>,
    display_rel_hint: Option<&str>,
) -> Result<(), String> {
    check_protected_image_path(
        raw,
        file_canon,
        file_canon,
        protected_paths,
        workspace_root,
        display_rel_hint,
    )
}

/// 统一执行本地图片的路径防穿越/防重解析、受保护路径（含工作区相对规则）与魔数尺寸校验。
///
/// `display_rel_hint` 为工具读图时记录的展示路径；为工作区相对路径时追加按工作区内语义复核受保护规则。
pub(crate) fn read_verified_image_bytes(
    raw: &str,
    protected_paths: &[String],
    workspace_root: Option<&Path>,
    display_rel_hint: Option<&str>,
    max_bytes: usize,
) -> Result<SafeReadImageBytes, String> {
    let (resolved, file_candidate, file_canon) = resolve_verified_image_target(raw)?;
    check_protected_image_path(
        raw,
        &resolved,
        &file_canon,
        protected_paths,
        workspace_root,
        display_rel_hint,
    )?;

    let ext = file_candidate
        .extension()
        .and_then(|s| s.to_str())
        .and_then(ImageFormat::from_extension)
        .ok_or_else(|| "不支持的图片文件扩展名（仅支持 PNG/JPEG/WebP/GIF）".to_owned())?;

    let max_bytes_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    let limit_label = format_byte_limit_label(max_bytes);
    let meta =
        fs::symlink_metadata(&file_candidate).map_err(|_| "读取图片文件元数据失败".to_owned())?;
    if meta.len() > max_bytes_u64 {
        return Err(format!("图片大小超过 {limit_label} 限制"));
    }

    let file = File::open(&file_candidate).map_err(|_| "打开本地图片文件失败".to_owned())?;
    let opened_meta = file
        .metadata()
        .map_err(|_| "校验已打开图片句柄元数据失败".to_owned())?;
    if !opened_meta.file_type().is_file() || opened_meta.len() > max_bytes_u64 {
        return Err(format!(
            "图片大小超过 {limit_label} 限制或目标不再是普通文件"
        ));
    }
    let post_canon =
        fs::canonicalize(&file_candidate).map_err(|_| "复核图片规范路径失败".to_owned())?;
    if !paths_equivalent(&post_canon, &file_canon) {
        return Err("图片路径在打开期间发生偏移，已拒绝".to_owned());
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
        return Err(format!("图片大小超过 {limit_label} 限制"));
    }

    let inspected =
        inspect_image_bytes(&bytes).map_err(|_| "图片魔数或像素尺寸校验失败".to_owned())?;
    if inspected.format != ext {
        return Err("图片文件扩展名与实际文件头格式不一致".to_owned());
    }
    if inspected.width == 0 || inspected.height == 0 {
        return Err("图片像素尺寸必须大于零".to_owned());
    }

    let raw_name = file_candidate
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let filename = sanitize_attachment_filename(raw_name, inspected.format.extension());
    let byte_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    Ok(SafeReadImageBytes {
        canonical_path: file_canon,
        format: inspected.format,
        filename,
        bytes,
        width: inspected.width,
        height: inspected.height,
        byte_size,
    })
}

fn read_single_safe_image(
    raw: &str,
    protected_paths: &[String],
) -> Result<PickedImageFileDto, String> {
    let safe =
        read_verified_image_bytes(raw, protected_paths, None, None, MAX_RAW_IMAGE_INTAKE_BYTES)?;
    Ok(PickedImageFileDto {
        filename: safe.filename,
        media_type: safe.format.media_type().to_owned(),
        width: safe.width,
        height: safe.height,
        byte_size: safe.byte_size,
        base64_data: STANDARD.encode(&safe.bytes),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        has_dot_or_traversal_segment, is_allowed_macos_root_alias_pair, strip_verbatim_drive_prefix,
    };

    #[test]
    fn root_alias_and_dot_traversal_guards_reject_untrusted_entries() {
        assert!(!is_allowed_macos_root_alias_pair(
            Path::new("/evil_link"),
            Path::new("/private/tmp")
        ));
        assert!(!is_allowed_macos_root_alias_pair(
            Path::new("/tmp"),
            Path::new("/Users/attacker")
        ));
        assert_eq!(
            cfg!(target_os = "macos"),
            is_allowed_macos_root_alias_pair(Path::new("/tmp"), Path::new("/private/tmp"))
        );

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
