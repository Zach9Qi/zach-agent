//! 每日凌晨 `01:00` 定时 + 随时手动触发的 Harness 轨迹级自我进化引擎。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Days, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

use crate::ci::{CiRunner, RealCiRunner};
use crate::driver::AgentDriver;
use crate::plan::{
    EvolutionEntry, EvolutionOutcome, HarnessConfig, HarnessMeta, HarnessPaths, LedgerEntry,
    RunSnapshot, append_jsonl, now_ms, parse_hh_mm, read_json, read_jsonl, write_json_atomic,
};
use crate::scheduler::{PipelineEngine, ResourcePools, ReviewOutput};
use crate::trace::{EvolveDigest, build_evolve_digest};
use crate::worktree::{
    WorktreeManager, changed_files_since, commit_all_if_dirty, current_branch, diff_since,
    resolve_ref,
};

#[derive(Debug, Clone, Default)]
pub struct EvolveOptions {
    pub digest_only: bool,
    pub since_override_ms: Option<i64>,
    pub base_branch_override: Option<String>,
}

#[derive(Debug, Clone)]
pub enum EvolveRunReport {
    BusyLocked {
        pid: u32,
    },
    SkippedEmpty {
        since_ms: i64,
    },
    DigestOnly {
        digest_path: PathBuf,
        digest: Box<EvolveDigest>,
    },
    Completed {
        digest_path: PathBuf,
        merged_commit: Option<String>,
        escalated_decisions: usize,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct LockPayload {
    pid: u32,
    started_at_ms: i64,
}

/// `.harness/runtime/evolve.lock` 防重文件锁，确保 `daemon`、OS 定时任务与手动 `cargo xtask evolve` 绝不并发冲撞。
#[derive(Debug)]
pub struct EvolveLockGuard {
    path: PathBuf,
}

impl Drop for EvolveLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl EvolveLockGuard {
    pub fn try_acquire(paths: &HarnessPaths) -> Result<Result<Self, u32>, String> {
        let lock_path = paths.evolve_lock_file();
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建 runtime 目录 {} 失败：{e}", parent.display()))?;
        }

        if lock_path.is_file() {
            if let Ok(existing) = read_json::<LockPayload>(&lock_path) {
                let age_ms = now_ms().saturating_sub(existing.started_at_ms);
                if age_ms < 3 * 3600 * 1000 && is_process_alive(existing.pid) {
                    return Ok(Err(existing.pid));
                }
            }
            let _ = fs::remove_file(&lock_path);
        }

        let payload = serde_json::to_vec(&LockPayload {
            pid: std::process::id(),
            started_at_ms: now_ms(),
        })
        .map_err(|e| format!("序列化 evolve.lock 失败：{e}"))?;

        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                file.write_all(&payload)
                    .map_err(|e| format!("写入 {} 失败：{e}", lock_path.display()))?;
                Ok(Ok(Self { path: lock_path }))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let pid = read_json::<LockPayload>(&lock_path).map_or(0, |p| p.pid);
                Ok(Err(pid))
            }
            Err(e) => Err(format!("获取进化锁 {} 失败：{e}", lock_path.display())),
        }
    }
}

fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        std::process::Command::new("tasklist")
            .args(["/FI", &filter, "/NH"])
            .output()
            .ok()
            .is_some_and(|out| String::from_utf8_lossy(&out.stdout).contains(&pid.to_string()))
    }
    #[cfg(unix)]
    {
        std::process::Command::new("ps")
            .args(["-p", &pid.to_string()])
            .output()
            .ok()
            .is_some_and(|out| out.status.success())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct EvolveAgentOutput {
    #[serde(default)]
    evidence: String,
    #[serde(default)]
    hypothesis: String,
    #[serde(default)]
    changes: Vec<String>,
    #[serde(default)]
    target_metric: String,
    #[serde(default)]
    previous_experiment_outcome: Option<String>,
    #[serde(default)]
    decisions_for_human: Vec<String>,
}

/// 执行一次完整的增量轨迹复盘与自我演进闭环。
pub async fn run_evolve(
    paths: &HarnessPaths,
    config: &HarnessConfig,
    driver: Arc<dyn AgentDriver>,
    ci_override: Option<Arc<dyn CiRunner>>,
    options: &EvolveOptions,
) -> Result<EvolveRunReport, String> {
    let lock_guard = match EvolveLockGuard::try_acquire(paths)? {
        Ok(guard) => guard,
        Err(pid) => return Ok(EvolveRunReport::BusyLocked { pid }),
    };

    let mut meta = HarnessMeta::load_or_default(paths)?;
    let since_ms = options.since_override_ms.unwrap_or(meta.last_evolve_at_ms);

    let traces = driver.collect_recent_traces(since_ms).await?;
    let recent_runs = load_recent_runs(paths, since_ms);
    let all_ledger: Vec<LedgerEntry> = read_jsonl(&paths.ledger_file())?;
    let recent_ledger: Vec<LedgerEntry> = all_ledger
        .into_iter()
        .filter(|e| e.timestamp_ms > since_ms)
        .collect();

    if traces.is_empty() && recent_runs.is_empty() && recent_ledger.is_empty() {
        drop(lock_guard);
        return Ok(EvolveRunReport::SkippedEmpty { since_ms });
    }

    let ts = now_ms();
    let evolve_id = format!("evolve-{ts}");
    let run_dir = paths.run_dir(&evolve_id);
    fs::create_dir_all(&run_dir)
        .map_err(|e| format!("创建进化运行目录 {} 失败：{e}", run_dir.display()))?;

    let mut effective_meta = meta.clone();
    effective_meta.last_evolve_at_ms = since_ms;
    let digest = build_evolve_digest(&effective_meta, &traces, &recent_runs, ts);
    let digest_path = run_dir.join("evolve_digest.json");
    write_json_atomic(&digest_path, &digest)?;

    if options.digest_only {
        return Ok(EvolveRunReport::DigestOnly {
            digest_path,
            digest: Box::new(digest),
        });
    }

    let pools = ResourcePools::from_config(paths, config)?;
    let ci_runner: Arc<dyn CiRunner> = ci_override.unwrap_or_else(|| {
        Arc::new(RealCiRunner::new(
            pools.rust_build_slots.clone(),
            Arc::clone(&pools.frontend_slots),
        ))
    });
    let engine = PipelineEngine::with_ci_runner(
        paths.clone(),
        config.clone(),
        pools,
        Arc::clone(&driver),
        Arc::clone(&ci_runner),
    );
    let worktrees = WorktreeManager::new(paths.clone());

    let base_branch = match &options.base_branch_override {
        Some(b) => b.clone(),
        None => current_branch(&paths.repo_root)
            .await?
            .unwrap_or_else(|| "main".to_owned()),
    };
    let branch_name = format!("harness/evolve/{ts}");
    let wt = worktrees
        .create_worktree(&evolve_id, &branch_name, &base_branch)
        .await?;

    let mut evo_history: Vec<EvolutionEntry> = read_jsonl(&paths.evolution_log_file())?;
    let op_dir = run_dir.join("ops").join("evolve");
    let out_file = op_dir.join("output.json");
    let prompt = build_evolve_prompt(
        &wt.path,
        &digest_path,
        &digest,
        &recent_ledger,
        evo_history.last(),
        &out_file,
    );

    let evolve_res = execute_evolve_in_worktree(
        paths,
        config,
        &engine,
        &*ci_runner,
        &worktrees,
        &base_branch,
        &wt,
        &run_dir,
        prompt,
    )
    .await;

    let _ = worktrees.remove_worktree(&wt, true).await;
    let (merged_commit, agent_out) = evolve_res?;

    if !agent_out.decisions_for_human.is_empty() {
        append_human_decisions(paths, &evolve_id, &agent_out.decisions_for_human)?;
    }

    update_evolution_log(
        paths,
        &mut evo_history,
        &agent_out,
        merged_commit.clone(),
        ts,
    )?;

    meta.last_evolve_at_ms = now_ms();
    if let Some(ref sha) = merged_commit {
        meta.last_evolve_commit = Some(sha.clone());
    }
    meta.baseline_metrics = Some(digest.evolution_comparison.current_metrics);
    meta.save(paths)?;

    drop(lock_guard);
    Ok(EvolveRunReport::Completed {
        digest_path,
        merged_commit,
        escalated_decisions: agent_out.decisions_for_human.len(),
    })
}

#[expect(clippy::too_many_arguments)]
async fn execute_evolve_in_worktree(
    paths: &HarnessPaths,
    config: &HarnessConfig,
    engine: &PipelineEngine,
    ci_runner: &dyn CiRunner,
    worktrees: &WorktreeManager,
    base_branch: &str,
    wt: &crate::worktree::WorktreeHandle,
    run_dir: &Path,
    prompt: String,
) -> Result<(Option<String>, EvolveAgentOutput), String> {
    let op_dir = run_dir.join("ops").join("evolve");
    let out_file = op_dir.join("output.json");
    let _ = engine
        .execute_agent_session(
            "[Evolve] 轨迹复盘与 Harness 自演进",
            prompt,
            wt.path.clone(),
            &op_dir,
            vec!["op:evolve".to_owned()],
        )
        .await?;

    let agent_out = read_json::<EvolveAgentOutput>(&out_file).unwrap_or_default();
    let _ =
        commit_all_if_dirty(&wt.path, "chore(harness): autonomous trajectory evolution").await?;
    let changed = changed_files_since(&wt.path, &wt.base_commit).await?;
    if changed.is_empty() {
        return Ok((None, agent_out));
    }

    // 1. 在独立编译槽中跑增量 CI（避免 Windows 锁死正在运行的 target/debug/xtask.exe）
    for round in 0..=config.max_ci_fix_rounds {
        let now_changed = changed_files_since(&wt.path, &wt.base_commit).await?;
        let ci = ci_runner.run_ci(&wt.path, &now_changed).await?;
        if ci.passed {
            break;
        }
        if round == config.max_ci_fix_rounds {
            return Err(format!(
                "Evolve 改动未能通过增量 CI：\n{}",
                ci.distilled_error.unwrap_or_default()
            ));
        }
        let fix_dir = run_dir.join("ops").join(format!("evolve-fix-ci-{round}"));
        let fix_prompt = format!(
            "# 修复 Evolve 自演进增量 CI 失败\n\n目标 Worktree：`{}`\n\n```text\n{}\n```\n",
            wt.path.display(),
            ci.distilled_error.unwrap_or_default()
        );
        let _ = engine
            .execute_agent_session(
                "[Evolve FixCI] 修复自演进门禁",
                fix_prompt,
                wt.path.clone(),
                &fix_dir,
                vec!["op:evolve_fix_ci".to_owned()],
            )
            .await?;
        let _ = commit_all_if_dirty(&wt.path, "fix(harness): pass evolve CI").await?;
    }

    // 2. 净室反膨胀 Review：拦截无效复杂度、僵化规则或防御性垃圾代码
    let diff = diff_since(&wt.path, &wt.base_commit).await?;
    let rev_dir = run_dir.join("ops").join("evolve-review");
    let rev_out_file = rev_dir.join("output.json");
    let rev_prompt = build_anti_bloat_review_prompt(&wt.path, &diff, &rev_out_file);
    let _ = engine
        .execute_agent_session(
            "[Evolve Review] 净室反膨胀审查",
            rev_prompt,
            wt.path.clone(),
            &rev_dir,
            vec!["op:evolve_review".to_owned()],
        )
        .await?;
    let rev = read_json::<ReviewOutput>(&rev_out_file).unwrap_or(ReviewOutput {
        verdict: "approve".to_owned(),
        findings: Vec::new(),
    });
    let blocking = rev.blocking_findings();
    if !blocking.is_empty() {
        let ref_dir = run_dir.join("ops").join("evolve-refine");
        let ref_prompt = format!(
            "# Evolve 反膨胀收敛\n\n目标 Worktree：`{}`\n请根据审查意见删繁就简或修复问题：\n```json\n{}\n```\n",
            wt.path.display(),
            serde_json::to_string_pretty(&blocking).unwrap_or_default()
        );
        let _ = engine
            .execute_agent_session(
                "[Evolve Refine] 反膨胀收敛",
                ref_prompt,
                wt.path.clone(),
                &ref_dir,
                vec!["op:evolve_refine".to_owned()],
            )
            .await?;
        let _ =
            commit_all_if_dirty(&wt.path, "refactor(harness): address anti-bloat review").await?;
        let final_changed = changed_files_since(&wt.path, &wt.base_commit).await?;
        if final_changed.is_empty() {
            return Ok((None, agent_out));
        }
        let ci = ci_runner.run_ci(&wt.path, &final_changed).await?;
        if !ci.passed {
            return Err(format!(
                "Evolve Refine 后未能通过增量 CI：\n{}",
                ci.distilled_error.unwrap_or_default()
            ));
        }
    }

    let current_head = resolve_ref(&wt.path, "HEAD").await?;
    if current_head == wt.base_commit {
        return Ok((None, agent_out));
    }
    let _ = paths;
    let merged = worktrees.fast_forward_base(&wt.branch, base_branch).await?;
    Ok((Some(merged), agent_out))
}

fn load_recent_runs(paths: &HarnessPaths, since_ms: i64) -> Vec<RunSnapshot> {
    let Ok(entries) = fs::read_dir(paths.runs_dir()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let state_file = entry.path().join("state.json");
        if let Ok(snap) = RunSnapshot::load(&state_file)
            && snap.updated_at_ms > since_ms
        {
            out.push(snap);
        }
    }
    out.sort_by_key(|s| s.started_at_ms);
    out
}

fn build_evolve_prompt(
    worktree_path: &Path,
    digest_path: &Path,
    digest: &EvolveDigest,
    recent_ledger: &[LedgerEntry],
    last_experiment: Option<&EvolutionEntry>,
    output_file: &Path,
) -> String {
    let digest_json = serde_json::to_string_pretty(digest).unwrap_or_default();
    let ledger_json = serde_json::to_string_pretty(recent_ledger).unwrap_or_default();
    let last_exp_block = last_experiment.map_or_else(
        || "无上一轮待核验实验。".to_owned(),
        |exp| serde_json::to_string_pretty(exp).unwrap_or_default(),
    );

    format!(
        "# Harness 轨迹级自主进化会话\n\n\
         - 目标隔离 Worktree（一切代码修改请在此目录内完成）：`{wt}`\n\
         - 完整 6 维取证报告路径：`{dp}`\n\n\
         ## 诊断与改造方法论\n\
         1. **先回验上轮实验**：对照下方 `evolution_comparison` 与上一轮实验记录；若上轮改动未带来 Token/耗时/重试率改善甚至劣化，**先行回滚删除无效复杂度**。\n\
         2. **按 `step_index` 下钻看现场**：对下方异常锚点，直接用 `read_file` 查看对应 `transcript_path` 在 `step_index` 附近的原文与 `thinking`，还原 Agent 当时为什么卡顿、重复读文件或试错。\n\
         3. **聚焦高价值抓手**：砍掉重复/无效上下文（预蒸馏提示词、调优折叠条件、删无用指导段落）、封装高频踩坑命令或环境预热、收紧 `ci.rs` 裁剪与 `Review` 信噪比、或针对 `ledger.jsonl` 高频模式做代码根因重构。\n\
         4. **反膨胀铁律**：保持 `crates/xtask` 极简，不堆防御胶水与空洞规则；真正拿不定主意的重大架构取舍不要强改，填入 `decisions_for_human` 交由人拍板。\n\n\
         ## 上一轮进化实验记录\n```json\n{last_exp_block}\n```\n\n\
         ## 本轮增量账本（ledger.jsonl）\n```json\n{ledger_json}\n```\n\n\
         ## 6 维定量体检摘要（evolve_digest.json）\n```json\n{digest_json}\n```\n\n\
         ## 产出约定（写入 `{out}`）\n\
         ```json\n\
         {{\n\
           \"evidence\": \"基于具体 transcript step_index 发现的核心浪费或痛点\",\n\
           \"hypothesis\": \"本次优化假设\",\n\
           \"changes\": [\"修改的文件与要点\"],\n\
           \"target_metric\": \"avg_task_tokens | cache_hit_rate | avg_task_duration_ms | avg_retries\",\n\
           \"previous_experiment_outcome\": \"validated | reverted | none\",\n\
           \"decisions_for_human\": []\n\
         }}\n\
         ```\n",
        wt = worktree_path.display(),
        dp = digest_path.display(),
        out = output_file.display()
    )
}

fn build_anti_bloat_review_prompt(worktree_path: &Path, diff: &str, output_file: &Path) -> String {
    format!(
        "# 净室反膨胀代码审查（只读，严禁修改源文件）\n\n\
         - 被审 Worktree：`{wt}`\n\
         - 请严格审视本次 Harness 自演进 Diff：\n\
           1. 是否存在真实 Bug、锁泄漏或边界缺陷？\n\
           2. 是否违反极简原则（引入了无实证支撑的臃肿配置、死规则框架、向后兼容胶水或过度防御代码）？\n\n\
         ```diff\n{diff}\n```\n\n\
         请将 JSON 结论写入 `{out}`：`{{\"verdict\": \"approve\" | \"request_changes\", \"findings\": [...]}}`。\n",
        wt = worktree_path.display(),
        out = output_file.display()
    )
}

fn append_human_decisions(
    paths: &HarnessPaths,
    evolve_id: &str,
    items: &[String],
) -> Result<(), String> {
    let file_path = paths.decisions_file();
    if let Some(parent) = file_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录 {} 失败：{e}", parent.display()))?;
    }
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file_path)
        .map_err(|e| format!("打开 {} 失败：{e}", file_path.display()))?;
    let stamp = Local::now().format("%Y-%m-%d %H:%M:%S");
    writeln!(f, "\n## [{stamp}] {evolve_id} 待拍板议题\n")
        .map_err(|e| format!("写入 {} 失败：{e}", file_path.display()))?;
    for item in items {
        writeln!(f, "- [ ] {item}")
            .map_err(|e| format!("写入 {} 失败：{e}", file_path.display()))?;
    }
    Ok(())
}

fn update_evolution_log(
    paths: &HarnessPaths,
    history: &mut Vec<EvolutionEntry>,
    agent_out: &EvolveAgentOutput,
    merged_commit: Option<String>,
    ts: i64,
) -> Result<(), String> {
    if let Some(last) = history.last_mut()
        && last.outcome == EvolutionOutcome::Pending
    {
        match agent_out.previous_experiment_outcome.as_deref() {
            Some("reverted") => last.outcome = EvolutionOutcome::Reverted,
            Some("validated") => last.outcome = EvolutionOutcome::Validated,
            _ => {}
        }
    }

    let new_outcome = if merged_commit.is_some() {
        EvolutionOutcome::Pending
    } else {
        EvolutionOutcome::NoChange
    };
    history.push(EvolutionEntry {
        timestamp_ms: ts,
        commit: merged_commit,
        evidence: agent_out.evidence.clone(),
        hypothesis: agent_out.hypothesis.clone(),
        changes: agent_out.changes.clone(),
        target_metric: agent_out.target_metric.clone(),
        outcome: new_outcome,
    });

    let log_path = paths.evolution_log_file();
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录 {} 失败：{e}", parent.display()))?;
    }
    let mut buf = String::new();
    for item in history {
        let line = serde_json::to_string(item)
            .map_err(|e| format!("序列化 evolution_log 条目失败：{e}"))?;
        buf.push_str(&line);
        buf.push('\n');
    }
    fs::write(&log_path, buf).map_err(|e| format!("写入 {} 失败：{e}", log_path.display()))?;
    let _ = append_jsonl::<EvolutionEntry>;
    Ok(())
}

// ---- 每日 01:00 定时调度器（零轮询常驻 daemon + OS 级定时任务安装） ----

/// 计算距离下一次当地时间 `HH:MM:00` 的精确睡眠时长。
pub fn duration_until_next_daily_run(
    now: DateTime<Local>,
    hh_mm: &str,
) -> Result<(DateTime<Local>, Duration), String> {
    let (hour, minute) = parse_hh_mm(hh_mm)?;
    let target_time =
        NaiveTime::from_hms_opt(hour, minute, 0).ok_or_else(|| format!("无效的时刻 `{hh_mm}`"))?;

    let today_naive = now.date_naive().and_time(target_time);
    let candidate = resolve_local_datetime(today_naive)?;
    let next_dt = if candidate > now {
        candidate
    } else {
        let tomorrow = now
            .date_naive()
            .checked_add_days(Days::new(1))
            .ok_or_else(|| "日期溢出".to_owned())?
            .and_time(target_time);
        resolve_local_datetime(tomorrow)?
    };

    let delta_ms = (next_dt.timestamp_millis() - now.timestamp_millis()).max(1_000);
    Ok((
        next_dt,
        Duration::from_millis(u64::try_from(delta_ms).unwrap_or(1_000)),
    ))
}

fn resolve_local_datetime(naive: chrono::NaiveDateTime) -> Result<DateTime<Local>, String> {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive).latest())
        .ok_or_else(|| format!("无法解析本地时间 `{naive}`"))
}

/// 轻量常驻时钟守护进程：精确 `sleep` 至每日 `evolve_daily_at`（默认 `01:00`）发起增量进化，零轮询开销。
pub async fn run_daemon<F>(
    paths: &HarnessPaths,
    config: &HarnessConfig,
    driver: Arc<dyn AgentDriver>,
    mut on_log: F,
) -> Result<(), String>
where
    F: FnMut(&str),
{
    loop {
        let (next_at, wait) = duration_until_next_daily_run(Local::now(), &config.evolve_daily_at)?;
        on_log(&format!(
            "[xtask daemon] 下次自动进化时间：{}（睡眠 {}s）",
            next_at.format("%Y-%m-%d %H:%M:%S"),
            wait.as_secs()
        ));

        tokio::select! {
            () = tokio::time::sleep(wait) => {
                on_log("[xtask daemon] 到达预定时刻，检查增量轨迹...");
                match run_evolve(paths, config, Arc::clone(&driver), None, &EvolveOptions::default()).await {
                    Ok(EvolveRunReport::SkippedEmpty { .. }) => {
                        on_log("[xtask daemon] 自上次进化以来无新增轨迹或账本，0 Token 静默跳过。");
                    }
                    Ok(EvolveRunReport::BusyLocked { pid }) => {
                        on_log(&format!("[xtask daemon] 已有进化进程 (PID={pid}) 正在运行，跳过本轮。"));
                    }
                    Ok(EvolveRunReport::Completed { merged_commit, escalated_decisions, .. }) => {
                        on_log(&format!(
                            "[xtask daemon] 进化完成：merged_commit={merged_commit:?}, decisions={escalated_decisions}"
                        ));
                    }
                    Ok(EvolveRunReport::DigestOnly { .. }) => {}
                    Err(err) => {
                        on_log(&format!("[xtask daemon] 进化执行出错：{err}"));
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                on_log("[xtask daemon] 收到退出信号，已停止定时守护。");
                return Ok(());
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleAction {
    Install,
    Uninstall,
    Status,
}

const OS_TASK_NAME: &str = "ZachAgentHarnessEvolve";

/// 向操作系统（Windows Task Scheduler `schtasks` / Unix `crontab`）注册、查询或卸载每日定时进化任务。
pub fn manage_os_schedule(
    paths: &HarnessPaths,
    action: ScheduleAction,
    hh_mm: &str,
    dry_run: bool,
) -> Result<String, String> {
    let (h, m) = parse_hh_mm(hh_mm)?;
    let normalized_time = format!("{h:02}:{m:02}");

    #[cfg(windows)]
    {
        manage_windows_schtasks(&paths.repo_root, action, &normalized_time, dry_run)
    }
    #[cfg(unix)]
    {
        manage_unix_crontab(&paths.repo_root, action, h, m, dry_run)
    }
}

#[cfg(windows)]
fn manage_windows_schtasks(
    repo_root: &Path,
    action: ScheduleAction,
    hh_mm: &str,
    dry_run: bool,
) -> Result<String, String> {
    let task_cmd = format!(
        "cmd.exe /C \"cd /d \"{}\" && cargo xtask evolve\"",
        repo_root.display()
    );
    let args: Vec<String> = match action {
        ScheduleAction::Install => vec![
            "/Create".to_owned(),
            "/SC".to_owned(),
            "DAILY".to_owned(),
            "/TN".to_owned(),
            OS_TASK_NAME.to_owned(),
            "/TR".to_owned(),
            task_cmd,
            "/ST".to_owned(),
            hh_mm.to_owned(),
            "/F".to_owned(),
        ],
        ScheduleAction::Uninstall => vec![
            "/Delete".to_owned(),
            "/TN".to_owned(),
            OS_TASK_NAME.to_owned(),
            "/F".to_owned(),
        ],
        ScheduleAction::Status => vec![
            "/Query".to_owned(),
            "/TN".to_owned(),
            OS_TASK_NAME.to_owned(),
        ],
    };

    let preview = format!("schtasks {}", args.join(" "));
    if dry_run {
        return Ok(format!("[dry-run] {preview}"));
    }

    let out = std::process::Command::new("schtasks")
        .args(&args)
        .output()
        .map_err(|e| format!("调用 schtasks 失败：{e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    if !out.status.success() {
        return Err(format!("`{preview}` 执行失败：{stderr} {stdout}"));
    }
    Ok(if stdout.is_empty() { preview } else { stdout })
}

#[cfg(unix)]
fn manage_unix_crontab(
    repo_root: &Path,
    action: ScheduleAction,
    hour: u32,
    minute: u32,
    dry_run: bool,
) -> Result<String, String> {
    let marker = format!("# {OS_TASK_NAME}");
    let cron_line = format!(
        "{minute} {hour} * * * cd '{}' && cargo xtask evolve {marker}",
        repo_root.display()
    );
    if dry_run {
        return Ok(format!("[dry-run] {action:?}: {cron_line}"));
    }

    let existing = std::process::Command::new("crontab")
        .arg("-l")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    match action {
        ScheduleAction::Status => {
            let found = existing
                .lines()
                .find(|l| l.contains(&marker))
                .unwrap_or("未注册 crontab 定时进化任务");
            Ok(found.to_owned())
        }
        ScheduleAction::Install | ScheduleAction::Uninstall => {
            let mut lines: Vec<&str> = existing.lines().filter(|l| !l.contains(&marker)).collect();
            let owned_line;
            if action == ScheduleAction::Install {
                owned_line = cron_line.clone();
                lines.push(&owned_line);
            }
            let mut payload = lines.join("\n");
            if !payload.is_empty() {
                payload.push('\n');
            }
            let mut child = std::process::Command::new("crontab")
                .arg("-")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| format!("启动 crontab 失败：{e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(payload.as_bytes())
                    .map_err(|e| format!("写入 crontab 内容失败：{e}"))?;
            }
            let status = child
                .wait()
                .map_err(|e| format!("等待 crontab 退出失败：{e}"))?;
            if !status.success() {
                return Err("更新 crontab 失败".to_owned());
            }
            Ok(format!("已更新 crontab ({action:?})"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{BoxFuture, LaunchSpec, RunState};

    #[derive(Debug)]
    struct EmptyTraceDriver;

    impl AgentDriver for EmptyTraceDriver {
        fn launch(&self, _spec: LaunchSpec) -> BoxFuture<'_, Result<String, String>> {
            panic!("无增量轨迹时绝不应启动任何 LLM 会话！");
        }
        fn poll(&self, _session_id: &str) -> BoxFuture<'_, Result<RunState, String>> {
            Box::pin(async { Ok(RunState::Idle) })
        }
        fn cancel(&self, _session_id: &str) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn zero_new_traces_exits_silently_with_zero_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HarnessPaths::new(tmp.path());
        let cfg = HarnessConfig::default();
        let report = run_evolve(
            &paths,
            &cfg,
            Arc::new(EmptyTraceDriver),
            None,
            &EvolveOptions::default(),
        )
        .await
        .unwrap();
        assert!(matches!(report, EvolveRunReport::SkippedEmpty { .. }));
        assert!(!paths.evolve_lock_file().exists());
    }

    #[test]
    fn calculates_next_daily_01_00_before_and_after_cutoff() {
        let before = Local
            .with_ymd_and_hms(2026, 12, 16, 0, 30, 0)
            .single()
            .unwrap();
        let (next1, wait1) = duration_until_next_daily_run(before, "01:00").unwrap();
        assert_eq!(next1.date_naive(), before.date_naive());
        assert_eq!(wait1.as_secs(), 30 * 60);

        let after = Local
            .with_ymd_and_hms(2026, 12, 16, 10, 0, 0)
            .single()
            .unwrap();
        let (next2, wait2) = duration_until_next_daily_run(after, "01:00").unwrap();
        assert_ne!(next2.date_naive(), after.date_naive());
        assert_eq!(wait2.as_secs(), 15 * 3600);
    }

    #[test]
    fn schedule_dry_run_renders_os_registration_command() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HarnessPaths::new(tmp.path());
        let preview = manage_os_schedule(&paths, ScheduleAction::Install, "01:00", true).unwrap();
        assert!(preview.contains("[dry-run]"));
        assert!(preview.contains("xtask evolve"));
    }
}
