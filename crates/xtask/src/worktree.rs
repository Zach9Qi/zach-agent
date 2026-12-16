//! 分支、Git Worktree、`node_modules` Junction、池化 `CARGO_TARGET_DIR` 与串行 Rebase/快进合入。

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::plan::{HarnessPaths, validate_safe_id};

/// 池化复用的 `CARGO_TARGET_DIR` 编译槽，兼顾并发免锁、温增量编译与 Windows 自更新免二进制文件锁。
#[derive(Debug, Clone)]
pub struct CompileSlotPool {
    semaphore: Arc<Semaphore>,
    slots: Arc<Mutex<VecDeque<(usize, PathBuf)>>>,
}

/// 单个编译槽的 RAII 租约，Drop 时自动归还槽位。
#[derive(Debug)]
pub struct CompileSlotLease {
    pub slot_index: usize,
    pub target_dir: PathBuf,
    slots: Arc<Mutex<VecDeque<(usize, PathBuf)>>>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl Drop for CompileSlotLease {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.slots.lock() {
            guard.push_back((self.slot_index, self.target_dir.clone()));
        }
    }
}

impl CompileSlotPool {
    pub fn new(base_dir: &Path, count: usize) -> Result<Self, String> {
        if count == 0 {
            return Err("编译槽数量必须 >= 1".to_owned());
        }
        let mut queue = VecDeque::with_capacity(count);
        for idx in 0..count {
            let slot_dir = base_dir.join(format!("slot-{idx}"));
            fs::create_dir_all(&slot_dir)
                .map_err(|e| format!("创建编译槽目录 {} 失败：{e}", slot_dir.display()))?;
            queue.push_back((idx, slot_dir));
        }
        Ok(Self {
            semaphore: Arc::new(Semaphore::new(count)),
            slots: Arc::new(Mutex::new(queue)),
        })
    }

    /// 异步申请一个空闲编译槽，返回 `(CompileSlotLease, 等待毫秒数)`。
    pub async fn acquire(&self) -> Result<(CompileSlotLease, u64), String> {
        let start = Instant::now();
        let permit = Arc::clone(&self.semaphore)
            .acquire_owned()
            .await
            .map_err(|e| format!("编译槽信号量已关闭：{e}"))?;
        let wait_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (slot_index, target_dir) = {
            let mut guard = self
                .slots
                .lock()
                .map_err(|_| "编译槽互斥锁已损坏".to_owned())?;
            guard
                .pop_front()
                .ok_or_else(|| "编译槽队列状态不一致：拿到许可但无可用槽".to_owned())?
        };
        Ok((
            CompileSlotLease {
                slot_index,
                target_dir,
                slots: Arc::clone(&self.slots),
                _permit: permit,
            },
            wait_ms,
        ))
    }
}

#[derive(Debug, Clone)]
pub struct WorktreeHandle {
    pub id: String,
    pub branch: String,
    pub path: PathBuf,
    pub base_commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseOutcome {
    Clean,
    Conflict {
        conflicted_files: Vec<String>,
        details: String,
    },
}

/// 管理 `.harness/worktrees/*` 生命周期与 Git 操作。
#[derive(Debug, Clone)]
pub struct WorktreeManager {
    paths: HarnessPaths,
    /// 串行化仓库级 `.git/config` 变更（`git worktree add/remove/prune` 与 `git branch -D`），消除多任务并发创建 Worktree 时的 `.git/config.lock` 争用。
    admin_lock: Arc<tokio::sync::Mutex<()>>,
}

impl WorktreeManager {
    #[must_use]
    pub fn new(paths: HarnessPaths) -> Self {
        Self {
            paths,
            admin_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    #[must_use]
    pub fn repo_root(&self) -> &Path {
        &self.paths.repo_root
    }

    /// 创建隔离的 Git Worktree，并在存在根 `node_modules` 时挂载目录 Junction / 软链接。
    pub async fn create_worktree(
        &self,
        worktree_id: &str,
        branch: &str,
        base_ref: &str,
    ) -> Result<WorktreeHandle, String> {
        validate_safe_id("Worktree", worktree_id)?;
        let _guard = self.admin_lock.lock().await;
        fs::create_dir_all(self.paths.worktrees_dir()).map_err(|e| {
            format!(
                "创建 worktrees 目录 {} 失败：{e}",
                self.paths.worktrees_dir().display()
            )
        })?;

        let wt_path = self.paths.worktrees_dir().join(worktree_id);
        if wt_path.exists() {
            detach_node_modules_junction(&wt_path)?;
            let _ = run_git(
                &self.paths.repo_root,
                &["worktree", "remove", "--force", &path_str(&wt_path)],
            )
            .await;
            if wt_path.exists() {
                fs::remove_dir_all(&wt_path)
                    .map_err(|e| format!("清理残留 worktree {} 失败：{e}", wt_path.display()))?;
            }
        }
        let _ = run_git(&self.paths.repo_root, &["worktree", "prune"]).await;

        let base_commit = resolve_ref(&self.paths.repo_root, base_ref).await?;
        run_git(
            &self.paths.repo_root,
            &[
                "worktree",
                "add",
                "-B",
                branch,
                &path_str(&wt_path),
                &base_commit,
            ],
        )
        .await?;

        let root_nm = self.paths.repo_root.join("node_modules");
        if root_nm.is_dir() {
            let wt_nm = wt_path.join("node_modules");
            link_node_modules_junction(&root_nm, &wt_nm)?;
        }

        Ok(WorktreeHandle {
            id: worktree_id.to_owned(),
            branch: branch.to_owned(),
            path: wt_path,
            base_commit,
        })
    }

    /// 先安全摘除 `node_modules` Junction（绝不递归触碰宿主 `node_modules`），再销毁 Worktree 与临时分支。
    pub async fn remove_worktree(
        &self,
        handle: &WorktreeHandle,
        delete_branch: bool,
    ) -> Result<(), String> {
        let _guard = self.admin_lock.lock().await;
        detach_node_modules_junction(&handle.path)?;
        if handle.path.exists() {
            let remove_res = run_git(
                &self.paths.repo_root,
                &["worktree", "remove", "--force", &path_str(&handle.path)],
            )
            .await;
            if remove_res.is_err() && handle.path.exists() {
                detach_node_modules_junction(&handle.path)?;
                fs::remove_dir_all(&handle.path).map_err(|e| {
                    format!("删除 worktree 目录 {} 失败：{e}", handle.path.display())
                })?;
            }
        }
        let _ = run_git(&self.paths.repo_root, &["worktree", "prune"]).await;
        if delete_branch {
            let _ = run_git(&self.paths.repo_root, &["branch", "-D", &handle.branch]).await;
        }
        Ok(())
    }

    /// 在目标 Worktree 中尝试将当前分支变基到最新 `base_branch`。
    pub async fn rebase_onto(
        &self,
        worktree_path: &Path,
        base_branch: &str,
    ) -> Result<RebaseOutcome, String> {
        let out = run_git_raw(worktree_path, &["rebase", base_branch]).await?;
        if out.status.success() {
            return Ok(RebaseOutcome::Clean);
        }
        let conflicted = list_conflicted_files(worktree_path).await?;
        let details = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout).trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
        Ok(RebaseOutcome::Conflict {
            conflicted_files: conflicted,
            details: details.trim().to_owned(),
        })
    }

    /// 冲突解决后继续变基（若 Agent 已在会话内自行执行完 `git rebase --continue` 则直接确认收口）。
    pub async fn continue_rebase(&self, worktree_path: &Path) -> Result<RebaseOutcome, String> {
        if !is_rebase_in_progress(worktree_path).await {
            let conflicted = list_conflicted_files(worktree_path).await?;
            if conflicted.is_empty() {
                return Ok(RebaseOutcome::Clean);
            }
            return Ok(RebaseOutcome::Conflict {
                conflicted_files: conflicted,
                details: "仍存在未合并文件".to_owned(),
            });
        }
        let _ = run_git_raw(worktree_path, &["add", "-A"]).await?;
        // 使用 Git 内置无子进程空编辑器 `:`，避免 Windows 下缺少 `true.exe` 导致 `rebase --continue` 失败。
        let out = run_git_raw(
            worktree_path,
            &["-c", "core.editor=:", "rebase", "--continue"],
        )
        .await?;
        if out.status.success() {
            return Ok(RebaseOutcome::Clean);
        }
        let conflicted = list_conflicted_files(worktree_path).await?;
        let details = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout).trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
        Ok(RebaseOutcome::Conflict {
            conflicted_files: conflicted,
            details: details.trim().to_owned(),
        })
    }

    pub async fn abort_rebase(&self, worktree_path: &Path) -> Result<(), String> {
        let _ = run_git_raw(worktree_path, &["rebase", "--abort"]).await?;
        Ok(())
    }

    /// 将已变基通过门禁的任务分支快进合入 `base_branch`，返回新的 `base_branch` Commit SHA。
    pub async fn fast_forward_base(
        &self,
        task_branch: &str,
        base_branch: &str,
    ) -> Result<String, String> {
        let _guard = self.admin_lock.lock().await;
        let current = current_branch(&self.paths.repo_root).await?;
        if current.as_deref() == Some(base_branch) {
            if has_dirty_tracked_files(&self.paths.repo_root).await? {
                return Err(format!(
                    "主工作区当前检出 `{base_branch}` 且存在未提交的已跟踪文件修改，拒绝快进合并以免覆盖本地修改"
                ));
            }
            run_git(&self.paths.repo_root, &["merge", "--ff-only", task_branch]).await?;
        } else {
            let refspec = format!("{task_branch}:{base_branch}");
            run_git(&self.paths.repo_root, &["fetch", ".", &refspec]).await?;
        }
        resolve_ref(&self.paths.repo_root, base_branch).await
    }
}

/// 为 Worktree 建立指向主仓 `node_modules` 的目录链接（Windows 用无需管理员权限的 Junction）。
pub fn link_node_modules_junction(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.symlink_metadata().is_ok() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dst)
            .arg(src)
            .output()
            .map_err(|e| format!("调用 mklink /J 创建 node_modules Junction 失败：{e}"))?;
        if !status.status.success() {
            return Err(format!(
                "创建 node_modules Junction 失败（{} -> {}）：{}",
                dst.display(),
                src.display(),
                String::from_utf8_lossy(&status.stderr).trim()
            ));
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst).map_err(|e| {
            format!(
                "创建 node_modules 软链接失败（{} -> {}）：{e}",
                dst.display(),
                src.display()
            )
        })
    }
}

/// 安全移除 Worktree 下的 `node_modules` Junction / 软链接本身，绝不递归删除目标目录内容。
pub fn detach_node_modules_junction(worktree_path: &Path) -> Result<(), String> {
    let nm = worktree_path.join("node_modules");
    let Ok(meta) = nm.symlink_metadata() else {
        return Ok(());
    };
    #[cfg(windows)]
    {
        if meta.file_type().is_symlink() || meta.is_dir() {
            // Windows 目录 Junction 的 remove_dir 仅移除重解析点本身，不会进入目标目录。
            fs::remove_dir(&nm)
                .or_else(|_| fs::remove_file(&nm))
                .map_err(|e| format!("摘除 node_modules Junction {} 失败：{e}", nm.display()))?;
        } else {
            fs::remove_file(&nm)
                .map_err(|e| format!("移除 node_modules 链接 {} 失败：{e}", nm.display()))?;
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        let _ = meta;
        fs::remove_file(&nm)
            .map_err(|e| format!("移除 node_modules 软链接 {} 失败：{e}", nm.display()))
    }
}

pub async fn resolve_ref(cwd: &Path, git_ref: &str) -> Result<String, String> {
    let out = run_git(cwd, &["rev-parse", git_ref]).await?;
    Ok(out.trim().to_owned())
}

pub async fn current_branch(cwd: &Path) -> Result<Option<String>, String> {
    let out = run_git(cwd, &["branch", "--show-current"]).await?;
    let trimmed = out.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_owned()))
    }
}

pub async fn has_dirty_tracked_files(cwd: &Path) -> Result<bool, String> {
    let out = run_git(cwd, &["status", "--porcelain", "--untracked-files=no"]).await?;
    Ok(out.lines().any(|line| !line.trim().is_empty()))
}

pub async fn has_uncommitted_changes(cwd: &Path) -> Result<bool, String> {
    let out = run_git(cwd, &["status", "--porcelain"]).await?;
    Ok(out
        .lines()
        .map(str::trim)
        .any(|line| !line.is_empty() && !line.ends_with(" node_modules")))
}

/// 若 Agent 已改好文件并输出完成结果但未手动 `git commit`，由 Harness 在其隔离分支自动收口提交。
pub async fn commit_all_if_dirty(cwd: &Path, message: &str) -> Result<bool, String> {
    if !has_uncommitted_changes(cwd).await? {
        return Ok(false);
    }
    run_git(cwd, &["add", "-A"]).await?;
    if !has_uncommitted_changes(cwd).await? {
        return Ok(false);
    }
    run_git(cwd, &["commit", "-m", message]).await?;
    Ok(true)
}

pub async fn changed_files_since(cwd: &Path, base_ref: &str) -> Result<Vec<String>, String> {
    let range = format!("{base_ref}...HEAD");
    let committed = run_git(cwd, &["diff", "--name-only", &range]).await?;
    let porcelain = run_git(cwd, &["status", "--porcelain"]).await?;

    let mut files: Vec<String> = committed
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.replace('\\', "/"))
        .collect();

    for line in porcelain.lines() {
        if line.len() > 3 {
            let raw = line[3..].trim();
            let path = raw.rsplit_once(" -> ").map_or(raw, |(_, dst)| dst);
            let norm = path.trim_matches('"').replace('\\', "/");
            if !norm.is_empty() && norm != "node_modules" && !norm.starts_with(".harness/") {
                files.push(norm);
            }
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

pub async fn diff_since(cwd: &Path, base_ref: &str) -> Result<String, String> {
    let range = format!("{base_ref}...HEAD");
    run_git(cwd, &["diff", &range]).await
}

async fn is_rebase_in_progress(cwd: &Path) -> bool {
    for marker in ["rebase-merge", "rebase-apply"] {
        if let Ok(rel) = run_git(cwd, &["rev-parse", "--git-path", marker]).await {
            let p = Path::new(rel.trim());
            let full = if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            };
            if full.exists() {
                return true;
            }
        }
    }
    false
}

async fn list_conflicted_files(cwd: &Path) -> Result<Vec<String>, String> {
    let out = run_git(cwd, &["diff", "--name-only", "--diff-filter=U"]).await?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

pub async fn run_git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let out = run_git_raw(cwd, args).await?;
    if !out.status.success() {
        return Err(format!(
            "git {} 在 {} 执行失败（code={:?}）：{}",
            args.join(" "),
            cwd.display(),
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

async fn run_git_raw(cwd: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .args(args)
        .current_dir(cwd)
        // 覆盖宿主终端可能注入的 GIT_EDITOR=false，使用 Git 内置空编辑器 `:` 并关闭交互提示，确保无头 rebase --continue 稳定通过。
        .env("GIT_EDITOR", ":")
        .env("GIT_SEQUENCE_EDITOR", ":")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .await
        .map_err(|e| format!("启动 git {} 失败：{e}", args.join(" ")))
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn init_temp_git_repo(dir: &Path) {
        run_git(dir, &["init", "-b", "main"]).await.unwrap();
        run_git(dir, &["config", "user.email", "test@zach.local"])
            .await
            .unwrap();
        run_git(dir, &["config", "user.name", "Zach Test"])
            .await
            .unwrap();
        run_git(dir, &["config", "core.autocrlf", "false"])
            .await
            .unwrap();
        fs::write(dir.join(".gitignore"), ".harness/\nnode_modules/\n").unwrap();
        fs::write(dir.join("README.md"), "hello\n").unwrap();
        run_git(dir, &["add", "."]).await.unwrap();
        run_git(dir, &["commit", "-m", "init"]).await.unwrap();
    }

    #[tokio::test]
    async fn worktree_lifecycle_preserves_host_node_modules_and_fast_forwards() {
        let tmp = tempfile::tempdir().unwrap();
        init_temp_git_repo(tmp.path()).await;

        let host_nm = tmp.path().join("node_modules").join("demo-pkg");
        fs::create_dir_all(&host_nm).unwrap();
        let sentinel = host_nm.join("index.js");
        fs::write(&sentinel, "export const ok = true;\n").unwrap();

        let paths = HarnessPaths::new(tmp.path());
        let mgr = WorktreeManager::new(paths);
        let wt = mgr
            .create_worktree("t1", "harness/test/t1", "main")
            .await
            .unwrap();

        assert!(
            wt.path
                .join("node_modules")
                .join("demo-pkg")
                .join("index.js")
                .is_file()
        );
        fs::write(wt.path.join("feature.txt"), "new feature\n").unwrap();
        assert!(
            commit_all_if_dirty(&wt.path, "feat: add feature")
                .await
                .unwrap()
        );
        assert_eq!(
            changed_files_since(&wt.path, &wt.base_commit)
                .await
                .unwrap(),
            vec!["feature.txt".to_owned()]
        );

        assert_eq!(
            mgr.rebase_onto(&wt.path, "main").await.unwrap(),
            RebaseOutcome::Clean
        );
        let merged_sha = mgr.fast_forward_base(&wt.branch, "main").await.unwrap();
        assert_eq!(merged_sha, resolve_ref(&wt.path, "HEAD").await.unwrap());
        assert!(tmp.path().join("feature.txt").is_file());

        mgr.remove_worktree(&wt, true).await.unwrap();
        assert!(!wt.path.exists());
        // 宿主 node_modules 必须完好无损
        assert_eq!(
            fs::read_to_string(&sentinel).unwrap(),
            "export const ok = true;\n"
        );
    }

    #[tokio::test]
    async fn compile_slot_pool_reuses_slots_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = CompileSlotPool::new(tmp.path(), 2).unwrap();
        let (s0, _) = pool.acquire().await.unwrap();
        let (s1, _) = pool.acquire().await.unwrap();
        assert_ne!(s0.slot_index, s1.slot_index);
        let released = s0.slot_index;
        drop(s0);
        let (s2, _) = pool.acquire().await.unwrap();
        assert_eq!(s2.slot_index, released);
    }
}
