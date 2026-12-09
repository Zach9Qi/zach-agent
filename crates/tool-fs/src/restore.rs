//! 两阶段安全文件磁盘还原原语（ADR-0023 第 3 节）。
//!
//! - Phase 1（全量预检）：对所有可还原目标（`Bytes` / `Absent`）逐级核验允许边界、禁用路径模式、
//!   区内外全祖先链符号链接/Windows 目录联接（reparse point）与规范路径一致性，兼容父目录已手删场景；
//!   任一条不通过即中止且零磁盘改动。
//! - Phase 2（内存备份 + 磁盘还原 + 空父目录清理）：预读待改写/待删除文件的当前字节作紧急回滚缓冲，
//!   依次安全重建缺失父目录并写回原字节或删除新建文件（失败先逆序用缓冲尽力回滚本批文件，绝不静默半途退出），
//!   全部成功后对去重并按深度由深到浅排序的 `created_parents` 仅调用 `fs::remove_dir` 清理真实空目录。

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use agent_core::FileSnapshotPreState;
use workspace_sandbox::{
    PathViolation, WindowsLexicalOutcome, find_denied_path_pattern, strip_display_path,
    validate_windows_path_lexical,
};

use crate::sandbox::{
    FsSandbox, FsSandboxConfig, OutsidePolicy, ResolvedTarget, is_symlink_or_reparse_link,
    paths_equivalent, snapshot_path_key,
};

/// 内存回滚备份单文件上限（32 MiB），避免异常大文件在预备份期耗尽内存。
const MAX_BACKUP_READ_BYTES: usize = 32 * 1024 * 1024;

/// 磁盘还原上下文配置（与工作区及当前持久化安全策略一致）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreConfig {
    pub workspace_root: PathBuf,
    pub extra_allowed_roots: Vec<PathBuf>,
    pub denied_path_patterns: Vec<String>,
}

impl RestoreConfig {
    #[must_use]
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            extra_allowed_roots: Vec::new(),
            denied_path_patterns: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_extra_allowed_roots(mut self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        self.extra_allowed_roots.extend(roots);
        self
    }

    #[must_use]
    pub fn with_denied_path_patterns(
        mut self,
        patterns: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.denied_path_patterns
            .extend(patterns.into_iter().map(Into::into));
        self
    }
}

/// 单条待还原文件计划（已按跨轮最早快照合并去重）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreFilePlan {
    pub canonical_path: String,
    pub relative_path: Option<String>,
    pub inside_workspace: bool,
    pub path_key: String,
    pub pre_state: FileSnapshotPreState,
}

/// Phase 2 执行结果统计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RestoreExecutionSummary {
    pub restored_files: usize,
    pub deleted_files: usize,
    pub skipped_unrestorable: usize,
}

struct ValidatedPlan<'a> {
    plan: &'a RestoreFilePlan,
    target: ResolvedTarget,
    file_currently_exists: bool,
}

struct BackupItem {
    path: PathBuf,
    previous_bytes: Option<Vec<u8>>,
    created_dirs: Vec<PathBuf>,
}

/// Phase 1：全量只读安全预检，不修改任何磁盘状态。
pub fn preflight_restore(config: &RestoreConfig, plans: &[RestoreFilePlan]) -> Result<(), String> {
    let sandbox = build_restore_sandbox(config)?;
    let _ = validate_all_plans(&sandbox, config, plans)?;
    Ok(())
}

/// Phase 1 全量预检 + Phase 2 内存备份、磁盘还原与新建空父目录清理。
pub fn execute_restore(
    config: &RestoreConfig,
    plans: &[RestoreFilePlan],
    created_parents: &[String],
) -> Result<RestoreExecutionSummary, String> {
    let sandbox = build_restore_sandbox(config)?;
    let validated = validate_all_plans(&sandbox, config, plans)?;

    // 预备份：全部待改写/待删除且当前存在的文件先读入内存缓冲，任一读取失败立即中止且零磁盘改动。
    let mut backups: Vec<BackupItem> = Vec::with_capacity(validated.len());
    for item in &validated {
        let previous_bytes = if item.file_currently_exists {
            Some(read_backup_bytes(&item.target.path)?)
        } else {
            None
        };
        backups.push(BackupItem {
            path: item.target.path.clone(),
            previous_bytes,
            created_dirs: Vec::new(),
        });
    }

    let mut summary = RestoreExecutionSummary {
        skipped_unrestorable: plans
            .iter()
            .filter(|p| matches!(p.pre_state, FileSnapshotPreState::Oversized { .. }))
            .count(),
        ..RestoreExecutionSummary::default()
    };

    let mut applied_count = 0usize;
    for (idx, item) in validated.iter().enumerate() {
        let step_result = apply_single_plan(&sandbox, item, &mut backups[idx]);
        match step_result {
            Ok(ApplyOutcome::Restored) => {
                summary.restored_files += 1;
                applied_count += 1;
            }
            Ok(ApplyOutcome::Deleted) => {
                summary.deleted_files += 1;
                applied_count += 1;
            }
            Ok(ApplyOutcome::AlreadyAbsent) => {
                applied_count += 1;
            }
            Err(err) => {
                rollback_applied(&backups[..=idx.min(applied_count)]);
                return Err(err);
            }
        }
    }

    let allowed_roots = collect_allowed_roots(&sandbox);
    cleanup_created_parents(created_parents, &allowed_roots);

    Ok(summary)
}

enum ApplyOutcome {
    Restored,
    Deleted,
    AlreadyAbsent,
}

fn build_restore_sandbox(config: &RestoreConfig) -> Result<FsSandbox, String> {
    // 还原阶段需允许已审批写入的区外文件（inside_workspace = false）重建缺失父目录，
    // 因此显式启用 AllowViaApprovalGate，同时仍无条件执行禁用路径与全祖先重解析点防护。
    let fs_cfg = FsSandboxConfig::new(&config.workspace_root)
        .with_extra_allowed_roots(config.extra_allowed_roots.clone())
        .with_denied_path_patterns(config.denied_path_patterns.clone())
        .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate);
    FsSandbox::new(fs_cfg).map_err(|err| format!("工作区根目录不可用，无法执行文件回退: {err}"))
}

fn collect_allowed_roots(sandbox: &FsSandbox) -> Vec<PathBuf> {
    let mut roots = vec![strip_display_path(sandbox.validator().workspace_root())];
    for extra in sandbox.validator().extra_allowed_roots() {
        roots.push(strip_display_path(extra));
    }
    roots
}

fn validate_all_plans<'a>(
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
        let root_clean = strip_display_path(&config.workspace_root);
        let root_str = root_clean.to_string_lossy();
        match validate_windows_path_lexical(&root_str, raw) {
            WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace { .. })
                if !plan.inside_workspace => {}
            WindowsLexicalOutcome::Violation(v) => {
                return Err(format!("快照目标路径触发安全拦截: {}", v.reason()));
            }
            WindowsLexicalOutcome::InsideWorkspace { .. } => {}
        }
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

fn read_backup_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|err| format!("备份待还原文件 `{}` 元数据失败: {err}", path.display()))?;
    if is_symlink_or_reparse_link(path, &meta) || meta.is_dir() {
        return Err(format!(
            "备份阶段发现目标已变为符号链接或目录，已中止: {}",
            path.display()
        ));
    }
    if meta.len() > MAX_BACKUP_READ_BYTES as u64 {
        return Err(format!(
            "目标文件 `{}` 当前大小 {} 字节超过安全备份上限（32 MiB），已中止回退",
            path.display(),
            meta.len()
        ));
    }
    let mut file = File::open(path)
        .map_err(|err| format!("打开待备份文件 `{}` 失败: {err}", path.display()))?;
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    let mut chunk = [0u8; 8 * 1024];
    loop {
        let n = file
            .read(&mut chunk)
            .map_err(|err| format!("读取待备份文件 `{}` 失败: {err}", path.display()))?;
        if n == 0 {
            break;
        }
        if buf.len().saturating_add(n) > MAX_BACKUP_READ_BYTES {
            return Err(format!(
                "目标文件 `{}` 读取期间超过安全备份上限（32 MiB），已中止回退",
                path.display()
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok(buf)
}

fn apply_single_plan(
    sandbox: &FsSandbox,
    item: &ValidatedPlan<'_>,
    backup: &mut BackupItem,
) -> Result<ApplyOutcome, String> {
    match &item.plan.pre_state {
        FileSnapshotPreState::Bytes(orig_bytes) => {
            let created = sandbox.create_missing_parents_safely(&item.target)?;
            backup.created_dirs = created.into_iter().map(PathBuf::from).collect();
            let final_path = sandbox.verify_before_write(&item.target)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&final_path)
                .map_err(|err| {
                    format!(
                        "无法打开文件用于还原 `{}`: {err}",
                        item.target.path.display()
                    )
                })?;
            file.write_all(orig_bytes)
                .and_then(|()| file.flush())
                .map_err(|err| format!("写回文件 `{}` 失败: {err}", item.target.path.display()))?;
            Ok(ApplyOutcome::Restored)
        }
        FileSnapshotPreState::Absent => match fs::symlink_metadata(&item.target.path) {
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(ApplyOutcome::AlreadyAbsent),
            Ok(meta) => {
                if is_symlink_or_reparse_link(&item.target.path, &meta) || meta.is_dir() {
                    return Err(format!(
                        "删除新建文件前发现目标已变更为符号链接或目录，已中止: {}",
                        item.target.path.display()
                    ));
                }
                let canon = fs::canonicalize(&item.target.path).map_err(|err| {
                    format!(
                        "删除新建文件前规范化 `{}` 失败: {err}",
                        item.target.path.display()
                    )
                })?;
                if snapshot_path_key(&canon) != item.plan.path_key {
                    return Err(format!(
                        "删除新建文件前检测到路径漂移，已中止: {}",
                        item.target.path.display()
                    ));
                }
                fs::remove_file(&canon).map_err(|err| {
                    format!("删除新建文件 `{}` 失败: {err}", item.target.path.display())
                })?;
                Ok(ApplyOutcome::Deleted)
            }
            Err(err) => Err(format!(
                "检查待删除文件 `{}` 元数据失败: {err}",
                item.target.path.display()
            )),
        },
        FileSnapshotPreState::Oversized { .. } => Ok(ApplyOutcome::AlreadyAbsent),
    }
}

fn rollback_applied(backups: &[BackupItem]) {
    for item in backups.iter().rev() {
        match &item.previous_bytes {
            Some(prev) => {
                if let Ok(meta) = fs::symlink_metadata(&item.path)
                    && (is_symlink_or_reparse_link(&item.path, &meta) || meta.is_dir())
                {
                    continue;
                }
                if let Ok(mut file) = OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&item.path)
                {
                    let _ = file.write_all(prev).and_then(|()| file.flush());
                }
            }
            None => {
                if let Ok(meta) = fs::symlink_metadata(&item.path)
                    && !is_symlink_or_reparse_link(&item.path, &meta)
                    && !meta.is_dir()
                {
                    let _ = fs::remove_file(&item.path);
                }
                for dir in item.created_dirs.iter().rev() {
                    if let Ok(meta) = fs::symlink_metadata(dir)
                        && !is_symlink_or_reparse_link(dir, &meta)
                        && meta.is_dir()
                    {
                        let _ = fs::remove_dir(dir);
                    }
                }
            }
        }
    }
}

fn cleanup_created_parents(created_parents: &[String], allowed_roots: &[PathBuf]) {
    let mut seen = HashSet::new();
    let mut dirs: Vec<(usize, String, PathBuf)> = Vec::new();
    for raw in created_parents {
        if raw.trim().is_empty() || raw.contains('\0') {
            continue;
        }
        let path = strip_display_path(Path::new(raw));
        let key = snapshot_path_key(&path);
        if !seen.insert(key.clone()) {
            continue;
        }
        if allowed_roots
            .iter()
            .any(|root| paths_equivalent(&path, root))
        {
            continue;
        }
        let depth = path.components().count();
        dirs.push((depth, key, path));
    }
    // 按路径组件深度由深到浅排序，同深度按 path_key 稳定排序。
    dirs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    for (_, _, dir) in dirs {
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        // 绝不在符号链接或 Windows 目录联接上调用 remove_dir。
        if is_symlink_or_reparse_link(&dir, &meta) || !meta.is_dir() {
            continue;
        }
        let _ = fs::remove_dir(&dir);
    }
}
