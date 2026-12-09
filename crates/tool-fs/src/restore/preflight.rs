//! 两阶段文件还原的 Phase 1 预检与全祖先路径安全校验原语。

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use agent_core::FileSnapshotPreState;
use workspace_sandbox::{
    PathViolation, WindowsLexicalOutcome, find_denied_path_pattern, strip_display_path,
    validate_windows_path_lexical,
};

use super::{RestoreConfig, RestoreFilePlan};
use crate::sandbox::{
    FsSandbox, FsSandboxConfig, OutsidePolicy, ResolvedTarget, is_symlink_or_reparse_link,
    paths_equivalent, snapshot_path_key,
};

pub(super) struct ValidatedPlan<'a> {
    pub(super) plan: &'a RestoreFilePlan,
    pub(super) target: ResolvedTarget,
    pub(super) file_currently_exists: bool,
}

pub(super) fn build_restore_sandbox(config: &RestoreConfig) -> Result<FsSandbox, String> {
    // 还原阶段需允许已审批写入的区外文件（inside_workspace = false）重建缺失父目录，
    // 因此显式启用 AllowViaApprovalGate，同时仍无条件执行禁用路径与全祖先重解析点防护。
    let fs_cfg = FsSandboxConfig::new(&config.workspace_root)
        .with_extra_allowed_roots(config.extra_allowed_roots.clone())
        .with_denied_path_patterns(config.denied_path_patterns.clone())
        .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate);
    FsSandbox::new(fs_cfg).map_err(|err| format!("工作区根目录不可用，无法执行文件回退: {err}"))
}

pub(super) fn collect_allowed_roots(sandbox: &FsSandbox) -> Vec<PathBuf> {
    let mut roots = vec![strip_display_path(sandbox.validator().workspace_root())];
    for extra in sandbox.validator().extra_allowed_roots() {
        roots.push(strip_display_path(extra));
    }
    roots
}

pub(super) fn validate_all_plans<'a>(
    sandbox: &FsSandbox,
    config: &RestoreConfig,
    plans: &'a [RestoreFilePlan],
) -> Result<Vec<ValidatedPlan<'a>>, String> {
    let allowed_roots = collect_allowed_roots(sandbox);
    let mut validated = Vec::with_capacity(plans.len());
    for plan in plans {
        if matches!(plan.pre_state, FileSnapshotPreState::Oversized { .. }) {
            continue;
        }
        validated.push(validate_single_plan(config, &allowed_roots, plan)?);
    }
    Ok(validated)
}

fn validate_single_plan<'a>(
    config: &RestoreConfig,
    allowed_roots: &[PathBuf],
    plan: &'a RestoreFilePlan,
) -> Result<ValidatedPlan<'a>, String> {
    let raw = plan.canonical_path.as_str();
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err("快照目标路径为空或包含非法空字符".to_owned());
    }
    if cfg!(windows) {
        validate_windows_lexical_against_roots(allowed_roots, raw, plan.inside_workspace)?;
    }

    let target_path = strip_display_path(Path::new(raw));
    if !target_path.is_absolute() {
        return Err(format!("快照目标路径必须为绝对路径: {raw}"));
    }
    if target_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(format!("快照目标路径包含非法父目录穿越分量: {raw}"));
    }
    if snapshot_path_key(&target_path) != plan.path_key {
        return Err(format!("快照路径键校验不一致，拒绝还原: {raw}"));
    }

    let (reconstructed, relative_path, file_currently_exists) = if plan.inside_workspace {
        validate_inside_ancestors(allowed_roots, &target_path, plan)?
    } else {
        validate_outside_ancestors(&target_path, plan)?
    };

    let reconstructed_str = reconstructed.to_string_lossy().into_owned();
    if let Some(pattern) = find_denied_path_pattern(
        &config.denied_path_patterns,
        plan.inside_workspace,
        relative_path.as_deref(),
        &reconstructed_str,
    ) {
        return Err(format!(
            "待还原路径命中当前禁止访问规则 `{pattern}`，已拒绝回退: {reconstructed_str}"
        ));
    }

    if snapshot_path_key(&reconstructed) != plan.path_key {
        return Err(format!(
            "待还原路径规范位置与快照记录不一致，已拒绝回退: {reconstructed_str}"
        ));
    }

    Ok(ValidatedPlan {
        plan,
        target: ResolvedTarget {
            path: reconstructed,
            relative_path,
            inside_workspace: plan.inside_workspace,
        },
        file_currently_exists,
    })
}

fn validate_windows_lexical_against_roots(
    allowed_roots: &[PathBuf],
    raw: &str,
    inside_workspace: bool,
) -> Result<(), String> {
    let mut last_outside: Option<PathViolation> = None;
    let mut matched_inside = false;
    for root in allowed_roots {
        let root_str = root.to_string_lossy();
        match validate_windows_path_lexical(&root_str, raw) {
            WindowsLexicalOutcome::InsideWorkspace { .. } => {
                matched_inside = true;
            }
            WindowsLexicalOutcome::Violation(v @ PathViolation::OutsideWorkspace { .. }) => {
                last_outside = Some(v);
            }
            WindowsLexicalOutcome::Violation(v) => {
                return Err(format!("快照目标路径触发安全拦截: {}", v.reason()));
            }
        }
    }
    if inside_workspace && !matched_inside {
        let reason = last_outside.map_or_else(
            || format!("目标路径 `{raw}` 越出当前允许的工作区根目录边界"),
            |v| v.reason(),
        );
        return Err(format!("快照目标路径触发安全拦截: {reason}"));
    }
    Ok(())
}

fn validate_inside_ancestors(
    allowed_roots: &[PathBuf],
    target_path: &Path,
    plan: &RestoreFilePlan,
) -> Result<(PathBuf, Option<String>, bool), String> {
    let Some((base_root, rel_segments)) = find_matching_allowed_root(allowed_roots, target_path)
    else {
        return Err(format!(
            "待还原路径超出当前允许的工作区根目录边界，已拒绝: {}",
            target_path.display()
        ));
    };
    if rel_segments.is_empty() {
        return Err(format!(
            "快照目标不能指向工作区根目录本身: {}",
            target_path.display()
        ));
    }

    let (deepest_existing, missing_tail, file_exists) =
        walk_and_verify_descendants(base_root, &rel_segments, plan)?;
    let reconstructed = reconstruct_canonical(&deepest_existing, &missing_tail)?;

    let Some((_, final_rel_segments)) = find_matching_allowed_root(allowed_roots, &reconstructed)
    else {
        return Err(format!(
            "待还原路径经规范化后越出工作区根目录边界，已拒绝: {}",
            reconstructed.display()
        ));
    };
    let rel_str = final_rel_segments
        .iter()
        .map(|seg| seg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    Ok((reconstructed, Some(rel_str), file_exists))
}

fn validate_outside_ancestors(
    target_path: &Path,
    plan: &RestoreFilePlan,
) -> Result<(PathBuf, Option<String>, bool), String> {
    let mut root_base = PathBuf::new();
    let mut normal_segments: Vec<OsString> = Vec::new();
    for comp in target_path.components() {
        match comp {
            Component::Prefix(p) => root_base.push(p.as_os_str()),
            Component::RootDir => root_base.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::Normal(seg) => normal_segments.push(seg.to_os_string()),
            Component::ParentDir => {
                return Err(format!(
                    "区外待还原路径包含非法 `..` 分量: {}",
                    target_path.display()
                ));
            }
        }
    }
    if root_base.as_os_str().is_empty() || normal_segments.is_empty() {
        return Err(format!(
            "区外待还原路径缺少合法根目录或文件名: {}",
            target_path.display()
        ));
    }

    match fs::metadata(&root_base) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(format!(
                "区外路径根目录不是有效目录: {}",
                root_base.display()
            ));
        }
        Err(err) => {
            return Err(format!(
                "区外路径根目录不可访问 `{}`: {err}",
                root_base.display()
            ));
        }
    }

    let (deepest_existing, missing_tail, file_exists) =
        walk_and_verify_descendants(&root_base, &normal_segments, plan)?;
    let reconstructed = reconstruct_canonical(&deepest_existing, &missing_tail)?;
    Ok((reconstructed, None, file_exists))
}

/// 从已确认存在的 `start_root` 沿 `segments` 逐级向下检查符号链接与 Windows 目录联接，
/// 返回 `(最深已存在祖先, 剩余未存在尾部分量, 目标文件当前是否存在)`。
fn walk_and_verify_descendants(
    start_root: &Path,
    segments: &[OsString],
    plan: &RestoreFilePlan,
) -> Result<(PathBuf, Vec<OsString>, bool), String> {
    let mut probe = start_root.to_path_buf();
    let mut deepest_existing = start_root.to_path_buf();
    let last_idx = segments.len().saturating_sub(1);

    for (idx, seg) in segments.iter().enumerate() {
        probe.push(seg);
        let is_target = idx == last_idx;
        match fs::symlink_metadata(&probe) {
            Ok(meta) => {
                if is_symlink_or_reparse_link(&probe, &meta) {
                    return Err(format!(
                        "待还原路径经过或指向符号链接/目录联接，已拒绝回退: {}",
                        probe.display()
                    ));
                }
                if is_target {
                    if meta.is_dir() {
                        return Err(format!(
                            "待还原目标当前已变为目录而非文件，已拒绝回退: {}",
                            probe.display()
                        ));
                    }
                    return Ok((probe, Vec::new(), true));
                }
                if !meta.is_dir() {
                    return Err(format!(
                        "待还原目标的祖先路径不是目录，已拒绝回退: {}",
                        probe.display()
                    ));
                }
                deepest_existing = probe.clone();
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let tail = segments[idx..].to_vec();
                return Ok((deepest_existing, tail, false));
            }
            Err(err) => {
                return Err(format!(
                    "检查待还原路径 `{}`（快照 `{}`）失败: {err}",
                    probe.display(),
                    plan.canonical_path
                ));
            }
        }
    }

    Ok((deepest_existing, Vec::new(), false))
}

fn reconstruct_canonical(
    deepest_existing: &Path,
    missing_tail: &[OsString],
) -> Result<PathBuf, String> {
    let canon = fs::canonicalize(deepest_existing).map_err(|err| {
        format!(
            "无法规范化待还原路径的最深已存在祖先 `{}`: {err}",
            deepest_existing.display()
        )
    })?;
    let mut full = strip_display_path(&canon);
    for seg in missing_tail {
        full.push(seg);
    }
    Ok(full)
}

fn find_matching_allowed_root<'a>(
    allowed_roots: &'a [PathBuf],
    target_path: &Path,
) -> Option<(&'a Path, Vec<OsString>)> {
    let target_comps: Vec<Component<'_>> = target_path.components().collect();
    for root in allowed_roots {
        let root_comps: Vec<Component<'_>> = root.components().collect();
        if target_comps.len() < root_comps.len() {
            continue;
        }
        let prefix_path: PathBuf = target_comps[..root_comps.len()].iter().collect();
        if paths_equivalent(&prefix_path, root) {
            let mut rel = Vec::with_capacity(target_comps.len() - root_comps.len());
            for comp in &target_comps[root_comps.len()..] {
                match comp {
                    Component::Normal(seg) => rel.push(seg.to_os_string()),
                    Component::CurDir => {}
                    _ => return None,
                }
            }
            return Some((root.as_path(), rel));
        }
    }
    None
}

/// 删除新建父目录前的全祖先安全复检：从所属安全根（区内为命中的 `allowed_roots`，区外为文件系统根）
/// 逐级向下验证每个祖先与目标目录自身均非符号链接/Windows 目录联接，并核验 `canonicalize` 后仍指向 `expected_key`。
pub(super) fn is_safe_directory_to_remove(
    dir: &Path,
    expected_key: &str,
    allowed_roots: &[PathBuf],
) -> bool {
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }

    let (start_root, segments, inside_allowed) =
        if let Some((base_root, rel)) = find_matching_allowed_root(allowed_roots, dir) {
            if rel.is_empty() {
                return false;
            }
            (base_root.to_path_buf(), rel, true)
        } else {
            let mut root_base = PathBuf::new();
            let mut normal = Vec::new();
            for comp in dir.components() {
                match comp {
                    Component::Prefix(p) => root_base.push(p.as_os_str()),
                    Component::RootDir => root_base.push(comp.as_os_str()),
                    Component::CurDir => {}
                    Component::Normal(seg) => normal.push(seg.to_os_string()),
                    Component::ParentDir => return false,
                }
            }
            if root_base.as_os_str().is_empty() || normal.is_empty() {
                return false;
            }
            (root_base, normal, false)
        };

    let mut probe = start_root;
    for seg in segments {
        probe.push(seg);
        let Ok(meta) = fs::symlink_metadata(&probe) else {
            return false;
        };
        if is_symlink_or_reparse_link(&probe, &meta) || !meta.is_dir() {
            return false;
        }
    }

    let Ok(canon) = fs::canonicalize(dir) else {
        return false;
    };
    let canon_display = strip_display_path(&canon);
    if snapshot_path_key(&canon_display) != expected_key {
        return false;
    }
    if inside_allowed && find_matching_allowed_root(allowed_roots, &canon_display).is_none() {
        return false;
    }
    true
}
