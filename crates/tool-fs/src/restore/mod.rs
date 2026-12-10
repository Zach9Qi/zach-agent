//! 两阶段安全文件磁盘还原原语（ADR-0023 第 3 节）。
//!
//! - Phase 1（全量预检）：对所有可还原目标（`Bytes` / `Absent`）逐级核验允许边界、禁用路径模式、
//!   区内外全祖先链符号链接/Windows 目录联接（reparse point）与规范路径一致性，兼容父目录已手删场景；
//!   任一条不通过即中止且零磁盘改动。
//! - Phase 2（内存备份 + 磁盘还原 + 空父目录清理）：预读待改写/待删除文件的当前字节作紧急回滚缓冲，
//!   依次安全重建缺失父目录并写回原字节或删除新建文件（失败先逆序用缓冲尽力回滚本批文件，绝不静默半途退出），
//!   全部成功后对去重并按深度由深到浅排序的 `created_parents` 仅调用 `fs::remove_dir` 清理真实空目录。

mod preflight;

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use agent_core::{FileSnapshotPreState, ignore_cleanup_err};
use workspace_sandbox::strip_display_path;

use self::preflight::{
    ValidatedPlan, build_restore_sandbox, collect_allowed_roots, is_safe_directory_to_remove,
    validate_all_plans,
};
use crate::sandbox::{FsSandbox, is_symlink_or_reparse_link, paths_equivalent, snapshot_path_key};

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

/// 绑定单个工作区配置的还原批次（用于跨工作区回退时保持每条快照各自工作区视角与统一原子回滚）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreBatch {
    pub config: RestoreConfig,
    pub plans: Vec<RestoreFilePlan>,
    pub created_parents: Vec<String>,
}

/// Phase 2 执行结果统计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RestoreExecutionSummary {
    pub restored_files: usize,
    pub deleted_files: usize,
    pub skipped_unrestorable: usize,
}

struct BackupItem {
    path: PathBuf,
    previous_bytes: Option<Vec<u8>>,
    created_dirs: Vec<PathBuf>,
}

enum ApplyOutcome {
    Restored,
    Deleted,
    AlreadyAbsent,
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
    let batch = RestoreBatch {
        config: config.clone(),
        plans: plans.to_vec(),
        created_parents: created_parents.to_vec(),
    };
    execute_restore_batches_with_hook(&[batch], |_| {})
}

/// 跨多工作区批次的原子还原：
/// - Phase 1 对每个批次各自构造独立 `FsSandbox` 全量预检（严禁合并根目录重算 `relative_path`）；
/// - Phase 2 统一预备份所有批次的待改写/待删除文件，再逐批应用，任一步失败即跨批次逆序回滚；
/// - 全部写/删成功后汇总全部批次允许根目录保护边界并安全清理各批 `created_parents`。
pub fn execute_restore_batches(
    batches: &[RestoreBatch],
) -> Result<RestoreExecutionSummary, String> {
    execute_restore_batches_with_hook(batches, |_| {})
}

#[cfg(test)]
fn execute_restore_with_hook<F>(
    config: &RestoreConfig,
    plans: &[RestoreFilePlan],
    created_parents: &[String],
    before_apply_step: F,
) -> Result<RestoreExecutionSummary, String>
where
    F: FnMut(usize),
{
    let batch = RestoreBatch {
        config: config.clone(),
        plans: plans.to_vec(),
        created_parents: created_parents.to_vec(),
    };
    execute_restore_batches_with_hook(&[batch], before_apply_step)
}

fn execute_restore_batches_with_hook<F>(
    batches: &[RestoreBatch],
    mut before_apply_step: F,
) -> Result<RestoreExecutionSummary, String>
where
    F: FnMut(usize),
{
    let mut sandboxes: Vec<FsSandbox> = Vec::with_capacity(batches.len());
    for batch in batches {
        sandboxes.push(build_restore_sandbox(&batch.config)?);
    }

    let mut validated_steps: Vec<(usize, ValidatedPlan<'_>)> = Vec::new();
    let mut summary = RestoreExecutionSummary::default();
    for (batch_idx, batch) in batches.iter().enumerate() {
        summary.skipped_unrestorable += batch
            .plans
            .iter()
            .filter(|p| matches!(p.pre_state, FileSnapshotPreState::Oversized { .. }))
            .count();
        let validated = validate_all_plans(&sandboxes[batch_idx], &batch.config, &batch.plans)?;
        for item in validated {
            validated_steps.push((batch_idx, item));
        }
    }

    // 预备份：全部批次中待改写/待删除且当前存在的文件先读入统一内存缓冲，任一读取失败立即中止且零磁盘改动。
    let mut backups: Vec<BackupItem> = Vec::with_capacity(validated_steps.len());
    for (_, item) in &validated_steps {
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

    let mut applied_count = 0usize;
    for (idx, (batch_idx, item)) in validated_steps.iter().enumerate() {
        before_apply_step(idx);
        let step_result = apply_single_plan(&sandboxes[*batch_idx], item, &mut backups[idx]);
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

    let mut all_allowed_roots: Vec<PathBuf> = Vec::new();
    for sandbox in &sandboxes {
        for root in collect_allowed_roots(sandbox) {
            if !all_allowed_roots
                .iter()
                .any(|existing| paths_equivalent(existing, &root))
            {
                all_allowed_roots.push(root);
            }
        }
    }
    let all_created_parents: Vec<String> = batches
        .iter()
        .flat_map(|batch| batch.created_parents.iter().cloned())
        .collect();
    cleanup_created_parents(&all_created_parents, &all_allowed_roots);

    Ok(summary)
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
                    ignore_cleanup_err(file.write_all(prev).and_then(|()| file.flush()));
                }
            }
            None => {
                if let Ok(meta) = fs::symlink_metadata(&item.path)
                    && !is_symlink_or_reparse_link(&item.path, &meta)
                    && !meta.is_dir()
                {
                    ignore_cleanup_err(fs::remove_file(&item.path));
                }
                for dir in item.created_dirs.iter().rev() {
                    if let Ok(meta) = fs::symlink_metadata(dir)
                        && !is_symlink_or_reparse_link(dir, &meta)
                        && meta.is_dir()
                    {
                        ignore_cleanup_err(fs::remove_dir(dir));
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

    for (_, key, dir) in dirs {
        if !is_safe_directory_to_remove(&dir, &key, allowed_roots) {
            continue;
        }
        ignore_cleanup_err(fs::remove_dir(&dir));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use agent_core::FileSnapshotPreState;
    use tempfile::TempDir;
    use workspace_sandbox::strip_display_path;

    use super::{
        RestoreBatch, RestoreConfig, RestoreFilePlan, execute_restore_batches_with_hook,
        execute_restore_with_hook, snapshot_path_key,
    };

    #[test]
    fn phase2_failure_rolls_back_earlier_restores_deletes_and_recreated_parents() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let ws = fs::canonicalize(temp.path()).expect("规范化工作区失败");

        // 第 1 项：Bytes 还原（磁盘当前为 mutated_1，原内容 orig_1）
        let file1 = ws.join("first.txt");
        fs::write(&file1, "mutated_1").expect("写 file1 失败");
        // 第 2 项：Absent 删除（磁盘当前为 new_created）
        let file2 = ws.join("second_new.txt");
        fs::write(&file2, "new_created").expect("写 file2 失败");
        // 第 3 项：Bytes 还原（父目录已被手删，在第 3 步执行前将目标位置替换为目录，真实触发 Phase 2 写回失败）
        let file3_dir = ws.join("third_parent");
        let file3 = file3_dir.join("third.txt");

        let plans = vec![
            RestoreFilePlan {
                canonical_path: strip_display_path(&file1).to_string_lossy().into_owned(),
                relative_path: Some("first.txt".into()),
                inside_workspace: true,
                path_key: snapshot_path_key(&file1),
                pre_state: FileSnapshotPreState::Bytes(b"orig_1".to_vec()),
            },
            RestoreFilePlan {
                canonical_path: strip_display_path(&file2).to_string_lossy().into_owned(),
                relative_path: Some("second_new.txt".into()),
                inside_workspace: true,
                path_key: snapshot_path_key(&file2),
                pre_state: FileSnapshotPreState::Absent,
            },
            RestoreFilePlan {
                canonical_path: strip_display_path(&file3).to_string_lossy().into_owned(),
                relative_path: Some("third_parent/third.txt".into()),
                inside_workspace: true,
                path_key: snapshot_path_key(&file3),
                pre_state: FileSnapshotPreState::Bytes(b"orig_3".to_vec()),
            },
        ];

        let err = execute_restore_with_hook(&RestoreConfig::new(&ws), &plans, &[], |step_idx| {
            if step_idx == 2 {
                // 模拟前 2 项已落盘后第 3 项目标突变为目录，真实触发 Phase 2 失败
                fs::create_dir_all(&file3).expect("制造目录冲突失败");
            }
        })
        .expect_err("第 3 项写入冲突必须返回 Err");
        assert!(err.contains("目录"), "错误应反映目标冲突: {err}");

        assert_eq!(
            fs::read_to_string(&file1).expect("读 file1 失败"),
            "mutated_1",
            "Phase 2 失败后第 1 项必须回滚为回退前内容"
        );
        assert_eq!(
            fs::read_to_string(&file2).expect("读 file2 失败"),
            "new_created",
            "Phase 2 失败后第 2 项被删文件必须由内存备份恢复"
        );
    }

    #[test]
    fn phase2_failure_cleans_up_recreated_parents_from_earlier_absent_file() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let ws = fs::canonicalize(temp.path()).expect("规范化工作区失败");

        // 第 1 项：Bytes 还原且原本磁盘不存在（父目录已手删，Phase 2 重建 a/b 并写出 file1）
        let dir_a = ws.join("a");
        let file1 = dir_a.join("b/recreated.txt");
        // 第 2 项：Bytes 还原，在第 2 步前被替换为目录真实触发失败
        let file2 = ws.join("conflict.txt");
        fs::write(&file2, "before_conflict").expect("写 file2 失败");

        let plans = vec![
            RestoreFilePlan {
                canonical_path: strip_display_path(&file1).to_string_lossy().into_owned(),
                relative_path: Some("a/b/recreated.txt".into()),
                inside_workspace: true,
                path_key: snapshot_path_key(&file1),
                pre_state: FileSnapshotPreState::Bytes(b"orig_recreated".to_vec()),
            },
            RestoreFilePlan {
                canonical_path: strip_display_path(&file2).to_string_lossy().into_owned(),
                relative_path: Some("conflict.txt".into()),
                inside_workspace: true,
                path_key: snapshot_path_key(&file2),
                pre_state: FileSnapshotPreState::Bytes(b"orig_2".to_vec()),
            },
        ];

        let _ = execute_restore_with_hook(&RestoreConfig::new(&ws), &plans, &[], |step_idx| {
            if step_idx == 1 {
                fs::remove_file(&file2).expect("删 file2 失败");
                fs::create_dir_all(&file2).expect("替换为目录失败");
            }
        })
        .expect_err("第 2 项冲突必须失败");

        assert!(!file1.exists(), "回滚后刚重建的文件必须被清理");
        assert!(!dir_a.exists(), "回滚后刚新建的空父目录链必须被清理");
    }

    #[test]
    fn execute_restore_batches_rolls_back_earlier_batch_on_later_batch_failure() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let ws1 = temp.path().join("ws1");
        let ws2 = temp.path().join("ws2");
        fs::create_dir_all(&ws1).expect("创建 ws1 失败");
        fs::create_dir_all(&ws2).expect("创建 ws2 失败");
        let ws1 = fs::canonicalize(&ws1).expect("规范化 ws1 失败");
        let ws2 = fs::canonicalize(&ws2).expect("规范化 ws2 失败");

        let f1 = ws1.join("a.txt");
        let f2 = ws2.join("b.txt");
        fs::write(&f1, "ws1-current").expect("写 f1 失败");
        fs::write(&f2, "ws2-current").expect("写 f2 失败");

        let batches = vec![
            RestoreBatch {
                config: RestoreConfig::new(&ws1),
                plans: vec![RestoreFilePlan {
                    canonical_path: strip_display_path(&f1).to_string_lossy().into_owned(),
                    relative_path: Some("a.txt".into()),
                    inside_workspace: true,
                    path_key: snapshot_path_key(&f1),
                    pre_state: FileSnapshotPreState::Bytes(b"ws1-orig".to_vec()),
                }],
                created_parents: Vec::new(),
            },
            RestoreBatch {
                config: RestoreConfig::new(&ws2),
                plans: vec![RestoreFilePlan {
                    canonical_path: strip_display_path(&f2).to_string_lossy().into_owned(),
                    relative_path: Some("b.txt".into()),
                    inside_workspace: true,
                    path_key: snapshot_path_key(&f2),
                    pre_state: FileSnapshotPreState::Bytes(b"ws2-orig".to_vec()),
                }],
                created_parents: Vec::new(),
            },
        ];

        let err = execute_restore_batches_with_hook(&batches, |step_idx| {
            if step_idx == 1 {
                fs::remove_file(&f2).expect("删 f2 失败");
                fs::create_dir_all(&f2).expect("制造目录冲突失败");
            }
        })
        .expect_err("第 2 批冲突必须失败");
        assert!(err.contains("目录"), "错误应反映目录冲突: {err}");
        assert_eq!(
            fs::read_to_string(&f1).expect("读 f1 失败"),
            "ws1-current",
            "第 2 批失败必须跨批次逆序回滚第 1 批已写回文件"
        );
    }
}
