//! Tokio 操作级并发流水线调度器：四类资源池正交限流、`CI ↔ Research` 跨任务重叠与按需折叠、净室 `Review → Refine` 闭环及变基冲突自动消解。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Notify, OwnedSemaphorePermit, Semaphore};

use crate::ci::{CiRunner, RealCiRunner};
use crate::driver::{AgentDriver, LaunchSpec, RunState};
use crate::plan::{
    CompiledPlan, HarnessConfig, HarnessPaths, LedgerEntry, OperationKind, OperationRecord,
    RunOverallStatus, RunSnapshot, TaskMilestone, TaskRunRecord, TaskSpec, append_jsonl, now_ms,
    read_json,
};
use crate::worktree::{
    CompileSlotPool, RebaseOutcome, WorktreeHandle, WorktreeManager, changed_files_since,
    commit_all_if_dirty, diff_since,
};

/// 四类正交资源池。
#[derive(Debug, Clone)]
pub struct ResourcePools {
    pub llm_slots: Arc<Semaphore>,
    pub rust_build_slots: CompileSlotPool,
    pub frontend_slots: Arc<Semaphore>,
    pub merge_slot: Arc<Semaphore>,
}

impl ResourcePools {
    pub fn from_config(paths: &HarnessPaths, config: &HarnessConfig) -> Result<Self, String> {
        let rust_build_slots =
            CompileSlotPool::new(&paths.cache_targets_dir(), config.rust_build_slots)?;
        Ok(Self {
            llm_slots: Arc::new(Semaphore::new(config.llm_slots)),
            rust_build_slots,
            frontend_slots: Arc::new(Semaphore::new(config.frontend_slots)),
            merge_slot: Arc::new(Semaphore::new(1)),
        })
    }
}

/// 早期 `Research` 会话产出的结构化侦察摘要，内联注入后续 `Implement` 提示词以避免二次摸索读盘。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResearchBrief {
    #[serde(default)]
    pub target_files: Vec<String>,
    #[serde(default)]
    pub key_contracts: Vec<String>,
    #[serde(default)]
    pub plan_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewFinding {
    pub id: String,
    #[serde(default = "default_blocking_severity")]
    pub severity: String,
    #[serde(default = "default_pattern_tag")]
    pub pattern_tag: String,
    #[serde(default)]
    pub files: Vec<String>,
    pub problem: String,
    pub actionable_fix: String,
}

fn default_blocking_severity() -> String {
    "blocking".to_owned()
}
fn default_pattern_tag() -> String {
    "code-defect".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewOutput {
    pub verdict: String,
    #[serde(default)]
    pub findings: Vec<ReviewFinding>,
}

impl ReviewOutput {
    #[must_use]
    pub fn blocking_findings(&self) -> Vec<ReviewFinding> {
        if self.verdict.eq_ignore_ascii_case("approve") {
            return Vec::new();
        }
        self.findings
            .iter()
            .filter(|f| !f.severity.eq_ignore_ascii_case("suggestion"))
            .cloned()
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefineResolution {
    pub finding_id: String,
    /// `"fixed"` 或 `"dismissed"`（误报写明理由直接略过）。
    pub disposition: String,
    #[serde(default)]
    pub pattern_tag: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub root_cause_fix: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RefineOutput {
    #[serde(default)]
    pub resolutions: Vec<RefineResolution>,
}

#[derive(Debug)]
struct SharedPipelineState {
    snapshot: RunSnapshot,
    research_briefs: BTreeMap<String, ResearchBrief>,
    verifying_worktrees: BTreeMap<String, PathBuf>,
    in_flight_tasks: BTreeSet<String>,
}

/// 并发流水线调度器上下文。
#[derive(Debug, Clone)]
pub struct PipelineEngine {
    paths: HarnessPaths,
    config: HarnessConfig,
    pools: ResourcePools,
    driver: Arc<dyn AgentDriver>,
    ci_runner: Arc<dyn CiRunner>,
    worktrees: WorktreeManager,
}

impl PipelineEngine {
    pub fn new(
        paths: HarnessPaths,
        config: HarnessConfig,
        driver: Arc<dyn AgentDriver>,
    ) -> Result<Self, String> {
        let pools = ResourcePools::from_config(&paths, &config)?;
        let ci_runner = Arc::new(RealCiRunner::new(
            pools.rust_build_slots.clone(),
            Arc::clone(&pools.frontend_slots),
        ));
        Ok(Self::with_ci_runner(
            paths, config, pools, driver, ci_runner,
        ))
    }

    #[must_use]
    pub fn with_ci_runner(
        paths: HarnessPaths,
        config: HarnessConfig,
        pools: ResourcePools,
        driver: Arc<dyn AgentDriver>,
        ci_runner: Arc<dyn CiRunner>,
    ) -> Self {
        let worktrees = WorktreeManager::new(paths.clone());
        Self {
            paths,
            config,
            pools,
            driver,
            ci_runner,
            worktrees,
        }
    }

    /// 执行整个已编译 Plan，返回最终 `RunSnapshot`。
    pub async fn execute_plan(&self, plan: &CompiledPlan) -> Result<RunSnapshot, String> {
        let run_id = format!("{}-{}", plan.spec.id, now_ms());
        let started_at_ms = now_ms();
        let tasks: Vec<TaskRunRecord> = plan
            .topo_order
            .iter()
            .filter_map(|id| plan.tasks_by_id.get(id))
            .map(|t| TaskRunRecord {
                task_id: t.id.clone(),
                milestone: TaskMilestone::Pending,
                exclusive: t.exclusive,
                folded_research: false,
                ci_fix_rounds: 0,
                review_rounds: 0,
                session_ids: Vec::new(),
                worktree_path: None,
                branch: None,
                merged_commit: None,
                started_at_ms: None,
                finished_at_ms: None,
                error: None,
            })
            .collect();

        let snapshot = RunSnapshot {
            run_id,
            plan_id: plan.spec.id.clone(),
            base_branch: plan.spec.base_branch.clone(),
            status: RunOverallStatus::Running,
            started_at_ms,
            updated_at_ms: started_at_ms,
            tasks,
            operations: Vec::new(),
        };
        snapshot.save(&self.paths)?;

        let state = Arc::new(Mutex::new(SharedPipelineState {
            snapshot,
            research_briefs: BTreeMap::new(),
            verifying_worktrees: BTreeMap::new(),
            in_flight_tasks: BTreeSet::new(),
        }));
        let notify = Arc::new(Notify::new());

        loop {
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if self.dispatch_step(plan, &state, &notify).await? {
                break;
            }
            notified.await;
        }

        let mut guard = state.lock().await;
        let all_merged = guard
            .snapshot
            .tasks
            .iter()
            .all(|t| t.milestone == TaskMilestone::Merged);
        guard.snapshot.status = if all_merged {
            RunOverallStatus::Succeeded
        } else {
            RunOverallStatus::Failed
        };
        guard.snapshot.updated_at_ms = now_ms();
        guard.snapshot.save(&self.paths)?;
        Ok(guard.snapshot.clone())
    }

    /// 单轮事件驱动派发：若全部任务均已落入终态返回 `Ok(true)`。
    async fn dispatch_step(
        &self,
        plan: &CompiledPlan,
        state: &Arc<Mutex<SharedPipelineState>>,
        notify: &Arc<Notify>,
    ) -> Result<bool, String> {
        let mut guard = state.lock().await;
        propagate_blocked_failures(plan, &mut guard.snapshot);

        let all_terminal = guard.in_flight_tasks.is_empty()
            && guard.snapshot.tasks.iter().all(|t| {
                matches!(
                    t.milestone,
                    TaskMilestone::Merged | TaskMilestone::Failed | TaskMilestone::Skipped
                )
            });
        if all_terminal {
            guard.snapshot.updated_at_ms = now_ms();
            guard.snapshot.save(&self.paths)?;
            return Ok(true);
        }

        // 若有 exclusive 大重构屏障任务正在运行，严格独占全仓，不启动任何其他操作。
        let exclusive_active = guard
            .snapshot
            .tasks
            .iter()
            .any(|t| t.exclusive && guard.in_flight_tasks.contains(&t.task_id));
        if exclusive_active {
            return Ok(false);
        }

        let milestones: BTreeMap<String, TaskMilestone> = guard
            .snapshot
            .tasks
            .iter()
            .map(|t| (t.task_id.clone(), t.milestone))
            .collect();
        let active_vec: Vec<String> = guard.in_flight_tasks.iter().cloned().collect();

        // 1. 优先派发所有前置依赖均已 Merged 的 Implement（或自动折叠的 Research+Implement）任务。
        let impl_candidates: Vec<String> = guard
            .snapshot
            .tasks
            .iter()
            .filter(|t| {
                t.milestone == TaskMilestone::Pending
                    && !guard.in_flight_tasks.contains(&t.task_id)
                    && plan.effective_deps.get(&t.task_id).is_none_or(|deps| {
                        deps.iter()
                            .all(|d| milestones.get(d) == Some(&TaskMilestone::Merged))
                    })
            })
            .map(|t| t.task_id.clone())
            .collect();

        for task_id in plan.rank_ready_tasks(&impl_candidates, &active_vec) {
            let Some(task_spec) = plan.tasks_by_id.get(&task_id).cloned() else {
                continue;
            };
            if task_spec.exclusive && !guard.in_flight_tasks.is_empty() {
                // exclusive 重构屏障必须等待所有在途任务彻底收口后独占启动。
                break;
            }
            let Ok(llm_permit) = Arc::clone(&self.pools.llm_slots).try_acquire_owned() else {
                break;
            };

            let brief = guard.research_briefs.get(&task_id).cloned();
            let folded = brief.is_none();
            guard.in_flight_tasks.insert(task_id.clone());
            if let Some(rec) = guard
                .snapshot
                .tasks
                .iter_mut()
                .find(|t| t.task_id == task_id)
            {
                rec.milestone = TaskMilestone::Implementing;
                rec.folded_research = folded;
                rec.started_at_ms.get_or_insert_with(now_ms);
            }
            guard.snapshot.updated_at_ms = now_ms();
            guard.snapshot.save(&self.paths)?;

            let engine = self.clone();
            let state_clone = Arc::clone(state);
            let notify_clone = Arc::clone(notify);
            let base_branch = plan.spec.base_branch.clone();
            let is_exclusive = task_spec.exclusive;
            tokio::spawn(async move {
                engine
                    .run_task_lifecycle(
                        task_spec,
                        base_branch,
                        brief,
                        llm_permit,
                        state_clone,
                        notify_clone,
                    )
                    .await;
            });

            if is_exclusive {
                return Ok(false);
            }
        }

        // 2. 利用剩余空闲 LlmSlot 提前启动下游任务的只读 Research（与上游 Verify CI / Review 重叠）。
        self.dispatch_early_research(plan, &mut guard, &milestones, state, notify)?;

        Ok(false)
    }

    fn dispatch_early_research(
        &self,
        plan: &CompiledPlan,
        guard: &mut SharedPipelineState,
        milestones: &BTreeMap<String, TaskMilestone>,
        state: &Arc<Mutex<SharedPipelineState>>,
        notify: &Arc<Notify>,
    ) -> Result<(), String> {
        let research_candidates: Vec<String> = guard
            .snapshot
            .tasks
            .iter()
            .filter(|t| {
                t.milestone == TaskMilestone::Pending
                    && !t.exclusive
                    && !guard.in_flight_tasks.contains(&t.task_id)
                    && !guard.research_briefs.contains_key(&t.task_id)
                    && can_overlap_early_research(plan, &t.task_id, milestones)
            })
            .map(|t| t.task_id.clone())
            .collect();

        let active_now: Vec<String> = guard.in_flight_tasks.iter().cloned().collect();
        for task_id in plan.rank_ready_tasks(&research_candidates, &active_now) {
            let Some(task_spec) = plan.tasks_by_id.get(&task_id).cloned() else {
                continue;
            };
            let Ok(llm_permit) = Arc::clone(&self.pools.llm_slots).try_acquire_owned() else {
                break;
            };
            let upstream_snapshots: Vec<(String, PathBuf)> = plan
                .effective_deps
                .get(&task_id)
                .into_iter()
                .flatten()
                .filter_map(|dep| {
                    guard
                        .verifying_worktrees
                        .get(dep)
                        .map(|p| (dep.clone(), p.clone()))
                })
                .collect();

            guard.in_flight_tasks.insert(task_id.clone());
            if let Some(rec) = guard
                .snapshot
                .tasks
                .iter_mut()
                .find(|t| t.task_id == task_id)
            {
                rec.milestone = TaskMilestone::Researching;
                rec.started_at_ms.get_or_insert_with(now_ms);
            }
            guard.snapshot.updated_at_ms = now_ms();
            guard.snapshot.save(&self.paths)?;

            let engine = self.clone();
            let state_clone = Arc::clone(state);
            let notify_clone = Arc::clone(notify);
            tokio::spawn(async move {
                engine
                    .run_early_research(
                        task_spec,
                        upstream_snapshots,
                        llm_permit,
                        state_clone,
                        notify_clone,
                    )
                    .await;
            });
        }
        Ok(())
    }

    async fn run_early_research(
        &self,
        task: TaskSpec,
        upstream_snapshots: Vec<(String, PathBuf)>,
        llm_permit: OwnedSemaphorePermit,
        state: Arc<Mutex<SharedPipelineState>>,
        notify: Arc<Notify>,
    ) {
        let run_id = { state.lock().await.snapshot.run_id.clone() };
        let op_dir = self
            .paths
            .run_dir(&run_id)
            .join("ops")
            .join(format!("{}-research", task.id));
        let output_file = op_dir.join("output.json");
        let prompt = build_research_prompt(&task, &upstream_snapshots, &output_file);

        let started_ms = now_ms();
        let res = self
            .execute_agent_session(
                &format!("[Research] {}: {}", task.id, task.title),
                prompt,
                self.paths.repo_root.clone(),
                &op_dir,
                vec![
                    format!("run:{run_id}"),
                    format!("task:{}", task.id),
                    "op:research".to_owned(),
                ],
            )
            .await;
        drop(llm_permit);
        let finished_ms = now_ms();

        let mut guard = state.lock().await;
        guard.in_flight_tasks.remove(&task.id);
        match res {
            Ok(sid) => {
                let brief = read_json::<ResearchBrief>(&output_file).unwrap_or(ResearchBrief {
                    target_files: task.touch_hints.clone(),
                    key_contracts: Vec::new(),
                    plan_summary: "Research 会话完成（未生成结构化摘要，回退使用 touch_hints）"
                        .to_owned(),
                });
                guard.research_briefs.insert(task.id.clone(), brief);
                if let Some(rec) = guard
                    .snapshot
                    .tasks
                    .iter_mut()
                    .find(|t| t.task_id == task.id)
                {
                    rec.session_ids.push(sid.clone());
                    rec.milestone = TaskMilestone::Pending;
                }
                guard.snapshot.operations.push(OperationRecord {
                    task_id: task.id,
                    kind: OperationKind::Research,
                    session_id: Some(sid),
                    slot_wait_ms: 0,
                    started_at_ms: started_ms,
                    finished_at_ms: finished_ms,
                    succeeded: true,
                    note: None,
                });
            }
            Err(err) => {
                // 只读侦察失败不直接打断主流程，退回折叠单会话模式继续推进。
                if let Some(rec) = guard
                    .snapshot
                    .tasks
                    .iter_mut()
                    .find(|t| t.task_id == task.id)
                {
                    rec.milestone = TaskMilestone::Pending;
                }
                guard.snapshot.operations.push(OperationRecord {
                    task_id: task.id,
                    kind: OperationKind::Research,
                    session_id: None,
                    slot_wait_ms: 0,
                    started_at_ms: started_ms,
                    finished_at_ms: finished_ms,
                    succeeded: false,
                    note: Some(err),
                });
            }
        }
        guard.snapshot.updated_at_ms = now_ms();
        let _ = guard.snapshot.save(&self.paths);
        drop(guard);
        notify.notify_waiters();
    }

    async fn run_task_lifecycle(
        &self,
        task: TaskSpec,
        base_branch: String,
        research_brief: Option<ResearchBrief>,
        initial_llm_permit: OwnedSemaphorePermit,
        state: Arc<Mutex<SharedPipelineState>>,
        notify: Arc<Notify>,
    ) {
        let outcome = self
            .drive_task_stages(
                &task,
                &base_branch,
                research_brief.as_ref(),
                initial_llm_permit,
                &state,
                &notify,
            )
            .await;

        let mut guard = state.lock().await;
        guard.in_flight_tasks.remove(&task.id);
        guard.verifying_worktrees.remove(&task.id);
        if let Some(rec) = guard
            .snapshot
            .tasks
            .iter_mut()
            .find(|t| t.task_id == task.id)
        {
            rec.finished_at_ms = Some(now_ms());
            match outcome {
                Ok(merged_sha) => {
                    rec.milestone = TaskMilestone::Merged;
                    rec.merged_commit = Some(merged_sha);
                }
                Err(err) => {
                    rec.milestone = TaskMilestone::Failed;
                    rec.error = Some(err);
                }
            }
        }
        guard.snapshot.updated_at_ms = now_ms();
        let _ = guard.snapshot.save(&self.paths);
        drop(guard);
        notify.notify_waiters();
    }

    async fn drive_task_stages(
        &self,
        task: &TaskSpec,
        base_branch: &str,
        research_brief: Option<&ResearchBrief>,
        initial_llm_permit: OwnedSemaphorePermit,
        state: &Arc<Mutex<SharedPipelineState>>,
        notify: &Arc<Notify>,
    ) -> Result<String, String> {
        let run_id = { state.lock().await.snapshot.run_id.clone() };
        let branch = format!("harness/{run_id}/{}", task.id);
        let wt = self
            .worktrees
            .create_worktree(&format!("{run_id}-{}", task.id), &branch, base_branch)
            .await?;

        {
            let mut guard = state.lock().await;
            if let Some(rec) = guard
                .snapshot
                .tasks
                .iter_mut()
                .find(|t| t.task_id == task.id)
            {
                rec.worktree_path = Some(wt.path.to_string_lossy().into_owned());
                rec.branch = Some(wt.branch.clone());
            }
            let _ = guard.snapshot.save(&self.paths);
        }

        let stage_res = self
            .execute_coding_verify_review_merge(
                &run_id,
                task,
                base_branch,
                &wt,
                research_brief,
                initial_llm_permit,
                state,
                notify,
            )
            .await;

        if stage_res.is_ok() {
            let _ = self.worktrees.remove_worktree(&wt, true).await;
        }
        stage_res
    }

    #[expect(clippy::too_many_arguments)]
    async fn execute_coding_verify_review_merge(
        &self,
        run_id: &str,
        task: &TaskSpec,
        base_branch: &str,
        wt: &WorktreeHandle,
        research_brief: Option<&ResearchBrief>,
        initial_llm_permit: OwnedSemaphorePermit,
        state: &Arc<Mutex<SharedPipelineState>>,
        notify: &Arc<Notify>,
    ) -> Result<String, String> {
        // 阶段 A：编码实现（持有初始 LlmSlot，完成后立即释放以供下游 Research 重叠使用）
        let op_kind = if research_brief.is_some() {
            OperationKind::Implement
        } else {
            OperationKind::ImplementFolded
        };
        let impl_dir = self
            .paths
            .run_dir(run_id)
            .join("ops")
            .join(format!("{}-implement", task.id));
        let impl_out = impl_dir.join("output.json");
        let impl_prompt = build_implement_prompt(task, &wt.path, research_brief, &impl_out);
        let impl_start = now_ms();
        let impl_sid = self
            .execute_agent_session(
                &format!("[Implement] {}: {}", task.id, task.title),
                impl_prompt,
                wt.path.clone(),
                &impl_dir,
                vec![
                    format!("run:{run_id}"),
                    format!("task:{}", task.id),
                    "op:implement".to_owned(),
                ],
            )
            .await?;
        let _ =
            commit_all_if_dirty(&wt.path, &format!("feat({}): {}", task.id, task.title)).await?;
        drop(initial_llm_permit);

        // 切换至 Verifying 并暴露快照路径，立刻唤醒调度器让下游任务启动重叠 Research！
        {
            let mut guard = state.lock().await;
            if let Some(rec) = guard
                .snapshot
                .tasks
                .iter_mut()
                .find(|t| t.task_id == task.id)
            {
                rec.milestone = TaskMilestone::Verifying;
                rec.session_ids.push(impl_sid.clone());
            }
            guard
                .verifying_worktrees
                .insert(task.id.clone(), wt.path.clone());
            guard.snapshot.operations.push(OperationRecord {
                task_id: task.id.clone(),
                kind: op_kind,
                session_id: Some(impl_sid),
                slot_wait_ms: 0,
                started_at_ms: impl_start,
                finished_at_ms: now_ms(),
                succeeded: true,
                note: if impl_out.is_file() {
                    None
                } else {
                    Some("missing_output_json".to_owned())
                },
            });
            let _ = guard.snapshot.save(&self.paths);
        }
        notify.notify_waiters();

        // 阶段 B：增量 CI 验证与自动修复闭环
        self.verify_and_fix_ci(run_id, task, wt, state).await?;

        // 阶段 C：净室静态 Review → 自主 Refine + 根因账本沉淀
        self.clean_room_review_loop(run_id, task, wt, state).await?;

        // 阶段 D：串行 MergeSlot 变基、冲突消解与快进合入
        self.serial_rebase_and_merge(run_id, task, base_branch, wt, state)
            .await
    }

    async fn verify_and_fix_ci(
        &self,
        run_id: &str,
        task: &TaskSpec,
        wt: &WorktreeHandle,
        state: &Arc<Mutex<SharedPipelineState>>,
    ) -> Result<(), String> {
        for round in 0..=self.config.max_ci_fix_rounds {
            let changed = changed_files_since(&wt.path, &wt.base_commit).await?;
            let ci_start = now_ms();
            let outcome = self.ci_runner.run_ci(&wt.path, &changed).await?;
            let ci_dir = self
                .paths
                .run_dir(run_id)
                .join("ops")
                .join(format!("{}-ci-{round}", task.id));
            fs::create_dir_all(&ci_dir)
                .map_err(|e| format!("创建 CI 日志目录 {} 失败：{e}", ci_dir.display()))?;
            let _ = fs::write(ci_dir.join("ci.log"), &outcome.raw_log);

            record_operation(
                &self.paths,
                state,
                OperationRecord {
                    task_id: task.id.clone(),
                    kind: OperationKind::VerifyCi,
                    session_id: None,
                    slot_wait_ms: outcome.slot_wait_ms,
                    started_at_ms: ci_start,
                    finished_at_ms: now_ms(),
                    succeeded: outcome.passed,
                    note: outcome.distilled_error.clone(),
                },
            )
            .await;

            if outcome.passed {
                return Ok(());
            }
            if round == self.config.max_ci_fix_rounds {
                return Err(format!(
                    "Task `{}` 增量 CI 连续失败超过上限（{} 轮）：\n{}",
                    task.id,
                    self.config.max_ci_fix_rounds,
                    outcome.distilled_error.unwrap_or_default()
                ));
            }

            let distilled = outcome
                .distilled_error
                .unwrap_or_else(|| "CI 失败，请查看 ci.log".to_owned());
            let (permit, wait_ms) = acquire_permit(&self.pools.llm_slots, "LlmSlot").await?;
            let fix_dir = self
                .paths
                .run_dir(run_id)
                .join("ops")
                .join(format!("{}-fix-ci-{round}", task.id));
            let fix_out = fix_dir.join("output.json");
            let fix_prompt = build_fix_ci_prompt(task, &wt.path, &distilled, &fix_out);
            let fix_start = now_ms();
            let sid = self
                .execute_agent_session(
                    &format!("[FixCI #{round}] {}", task.id),
                    fix_prompt,
                    wt.path.clone(),
                    &fix_dir,
                    vec![
                        format!("run:{run_id}"),
                        format!("task:{}", task.id),
                        "op:fix_ci".to_owned(),
                    ],
                )
                .await?;
            let _ =
                commit_all_if_dirty(&wt.path, &format!("fix({}): pass incremental CI", task.id))
                    .await?;
            drop(permit);

            {
                let mut guard = state.lock().await;
                if let Some(rec) = guard
                    .snapshot
                    .tasks
                    .iter_mut()
                    .find(|t| t.task_id == task.id)
                {
                    rec.ci_fix_rounds += 1;
                    rec.session_ids.push(sid.clone());
                }
                guard.snapshot.operations.push(OperationRecord {
                    task_id: task.id.clone(),
                    kind: OperationKind::FixCi,
                    session_id: Some(sid),
                    slot_wait_ms: wait_ms,
                    started_at_ms: fix_start,
                    finished_at_ms: now_ms(),
                    succeeded: true,
                    note: None,
                });
                let _ = guard.snapshot.save(&self.paths);
            }
        }
        Ok(())
    }

    async fn clean_room_review_loop(
        &self,
        run_id: &str,
        task: &TaskSpec,
        wt: &WorktreeHandle,
        state: &Arc<Mutex<SharedPipelineState>>,
    ) -> Result<(), String> {
        for round in 0..self.config.max_review_rounds {
            let diff = diff_since(&wt.path, &wt.base_commit).await?;
            if diff.trim().is_empty() {
                return Ok(());
            }
            let (permit, wait_ms) = acquire_permit(&self.pools.llm_slots, "LlmSlot").await?;
            let rev_dir = self
                .paths
                .run_dir(run_id)
                .join("ops")
                .join(format!("{}-review-{round}", task.id));
            let rev_out = rev_dir.join("output.json");
            let rev_prompt = build_review_prompt(task, &wt.path, &diff, &rev_out);
            let rev_start = now_ms();
            let rev_sid = self
                .execute_agent_session(
                    &format!("[Review #{round}] {}", task.id),
                    rev_prompt,
                    wt.path.clone(),
                    &rev_dir,
                    vec![
                        format!("run:{run_id}"),
                        format!("task:{}", task.id),
                        "op:review".to_owned(),
                    ],
                )
                .await?;
            drop(permit);

            let review_parsed = read_json::<ReviewOutput>(&rev_out).unwrap_or(ReviewOutput {
                verdict: "approve".to_owned(),
                findings: Vec::new(),
            });
            let blocking = review_parsed.blocking_findings();

            {
                let mut guard = state.lock().await;
                if let Some(rec) = guard
                    .snapshot
                    .tasks
                    .iter_mut()
                    .find(|t| t.task_id == task.id)
                {
                    rec.review_rounds += 1;
                    rec.session_ids.push(rev_sid.clone());
                }
                guard.snapshot.operations.push(OperationRecord {
                    task_id: task.id.clone(),
                    kind: OperationKind::Review,
                    session_id: Some(rev_sid),
                    slot_wait_ms: wait_ms,
                    started_at_ms: rev_start,
                    finished_at_ms: now_ms(),
                    succeeded: true,
                    note: Some(format!("blocking_findings={}", blocking.len())),
                });
                let _ = guard.snapshot.save(&self.paths);
            }

            if blocking.is_empty() {
                return Ok(());
            }

            // 自主 Refine：误报略过，真问题以根因重构+单测修复并记入 ledger.jsonl
            let (ref_permit, ref_wait) = acquire_permit(&self.pools.llm_slots, "LlmSlot").await?;
            let ref_dir = self
                .paths
                .run_dir(run_id)
                .join("ops")
                .join(format!("{}-refine-{round}", task.id));
            let ref_out = ref_dir.join("output.json");
            let ref_prompt = build_refine_prompt(task, &wt.path, &blocking, &ref_out);
            let ref_start = now_ms();
            let ref_sid = self
                .execute_agent_session(
                    &format!("[Refine #{round}] {}", task.id),
                    ref_prompt,
                    wt.path.clone(),
                    &ref_dir,
                    vec![
                        format!("run:{run_id}"),
                        format!("task:{}", task.id),
                        "op:refine".to_owned(),
                    ],
                )
                .await?;
            let changed_code = commit_all_if_dirty(
                &wt.path,
                &format!("refactor({}): address clean-room review findings", task.id),
            )
            .await?;
            drop(ref_permit);

            let refine_parsed = read_json::<RefineOutput>(&ref_out).unwrap_or_default();
            for item in &refine_parsed.resolutions {
                if item.disposition.eq_ignore_ascii_case("fixed") {
                    let tag = if item.pattern_tag.trim().is_empty() {
                        "root-cause-fix".to_owned()
                    } else {
                        item.pattern_tag.clone()
                    };
                    let _ = append_jsonl(
                        &self.paths.ledger_file(),
                        &LedgerEntry {
                            timestamp_ms: now_ms(),
                            run_id: run_id.to_owned(),
                            task_id: task.id.clone(),
                            pattern_tag: tag,
                            summary: item.summary.clone(),
                            root_cause_fix: item.root_cause_fix.clone(),
                            files: item.files.clone(),
                        },
                    );
                }
            }

            {
                let mut guard = state.lock().await;
                if let Some(rec) = guard
                    .snapshot
                    .tasks
                    .iter_mut()
                    .find(|t| t.task_id == task.id)
                {
                    rec.session_ids.push(ref_sid.clone());
                }
                guard.snapshot.operations.push(OperationRecord {
                    task_id: task.id.clone(),
                    kind: OperationKind::Refine,
                    session_id: Some(ref_sid),
                    slot_wait_ms: ref_wait,
                    started_at_ms: ref_start,
                    finished_at_ms: now_ms(),
                    succeeded: true,
                    note: None,
                });
                let _ = guard.snapshot.save(&self.paths);
            }

            let all_dismissed = !refine_parsed.resolutions.is_empty()
                && refine_parsed
                    .resolutions
                    .iter()
                    .all(|r| r.disposition.eq_ignore_ascii_case("dismissed"));
            if changed_code || !all_dismissed {
                self.verify_and_fix_ci(run_id, task, wt, state).await?;
            }
            if all_dismissed {
                return Ok(());
            }
        }
        Ok(())
    }

    async fn serial_rebase_and_merge(
        &self,
        run_id: &str,
        task: &TaskSpec,
        base_branch: &str,
        wt: &WorktreeHandle,
        state: &Arc<Mutex<SharedPipelineState>>,
    ) -> Result<String, String> {
        let (_merge_permit, merge_wait) =
            acquire_permit(&self.pools.merge_slot, "MergeSlot").await?;
        let merge_start = now_ms();
        let current_base_sha =
            crate::worktree::resolve_ref(self.worktrees.repo_root(), base_branch).await?;
        let base_moved = current_base_sha != wt.base_commit;

        if base_moved {
            match self.worktrees.rebase_onto(&wt.path, base_branch).await? {
                RebaseOutcome::Clean => {}
                RebaseOutcome::Conflict {
                    conflicted_files,
                    details,
                } => {
                    self.resolve_rebase_conflict(
                        run_id,
                        task,
                        wt,
                        &conflicted_files,
                        &details,
                        state,
                    )
                    .await?;
                }
            }
            // 基线前移变基后补跑一次增量 CI，防止语义级合并破损。
            self.verify_and_fix_ci(run_id, task, wt, state).await?;
        }

        let merged_sha = self
            .worktrees
            .fast_forward_base(&wt.branch, base_branch)
            .await?;

        record_operation(
            &self.paths,
            state,
            OperationRecord {
                task_id: task.id.clone(),
                kind: OperationKind::Merge,
                session_id: None,
                slot_wait_ms: merge_wait,
                started_at_ms: merge_start,
                finished_at_ms: now_ms(),
                succeeded: true,
                note: Some(merged_sha.clone()),
            },
        )
        .await;

        Ok(merged_sha)
    }

    async fn resolve_rebase_conflict(
        &self,
        run_id: &str,
        task: &TaskSpec,
        wt: &WorktreeHandle,
        conflicted_files: &[String],
        details: &str,
        state: &Arc<Mutex<SharedPipelineState>>,
    ) -> Result<(), String> {
        let (llm_permit, wait_ms) = acquire_permit(&self.pools.llm_slots, "LlmSlot").await?;
        let op_dir = self
            .paths
            .run_dir(run_id)
            .join("ops")
            .join(format!("{}-conflict", task.id));
        let out_file = op_dir.join("output.json");
        let prompt = build_conflict_prompt(task, &wt.path, conflicted_files, details, &out_file);
        let started_ms = now_ms();
        let sid_res = self
            .execute_agent_session(
                &format!("[ResolveConflict] {}", task.id),
                prompt,
                wt.path.clone(),
                &op_dir,
                vec![
                    format!("run:{run_id}"),
                    format!("task:{}", task.id),
                    "op:conflict".to_owned(),
                ],
            )
            .await;
        drop(llm_permit);

        let sid = match sid_res {
            Ok(s) => s,
            Err(e) => {
                let _ = self.worktrees.abort_rebase(&wt.path).await;
                return Err(e);
            }
        };

        let cont = self.worktrees.continue_rebase(&wt.path).await?;
        let (clean, cont_note) = match &cont {
            RebaseOutcome::Clean => (true, None),
            RebaseOutcome::Conflict { details, .. } => (false, Some(details.clone())),
        };

        record_operation(
            &self.paths,
            state,
            OperationRecord {
                task_id: task.id.clone(),
                kind: OperationKind::ResolveConflict,
                session_id: Some(sid),
                slot_wait_ms: wait_ms,
                started_at_ms: started_ms,
                finished_at_ms: now_ms(),
                succeeded: clean,
                note: cont_note.clone(),
            },
        )
        .await;

        if !clean {
            let _ = self.worktrees.abort_rebase(&wt.path).await;
            return Err(format!(
                "Task `{}` 变基冲突未能自动消解干净：{}",
                task.id,
                cont_note.unwrap_or_default()
            ));
        }
        Ok(())
    }

    /// 写入 `prompt.md`，拉起会话并轮询至结束（超时自动取消）。
    pub async fn execute_agent_session(
        &self,
        title: &str,
        prompt: String,
        cwd: PathBuf,
        op_dir: &Path,
        tags: Vec<String>,
    ) -> Result<String, String> {
        fs::create_dir_all(op_dir)
            .map_err(|e| format!("创建操作目录 {} 失败：{e}", op_dir.display()))?;
        let prompt_file = op_dir.join("prompt.md");
        let output_file = op_dir.join("output.json");
        fs::write(&prompt_file, &prompt)
            .map_err(|e| format!("写入 {} 失败：{e}", prompt_file.display()))?;

        let session_id = self
            .driver
            .launch(LaunchSpec {
                title: title.to_owned(),
                prompt,
                cwd,
                prompt_file,
                output_file: output_file.clone(),
                model: self.config.antigravity.model.clone(),
                tags,
            })
            .await?;

        let deadline = Instant::now() + Duration::from_secs(self.config.operation_timeout_secs);
        let poll_interval = Duration::from_millis(self.config.poll_interval_ms.max(10));
        let mut saw_running_or_settled = false;

        loop {
            if Instant::now() >= deadline {
                let _ = self.driver.cancel(&session_id).await;
                return Err(format!(
                    "会话 `{session_id}` ({title}) 超过 {}s 超时上限，已自动取消",
                    self.config.operation_timeout_secs
                ));
            }
            tokio::time::sleep(poll_interval).await;
            match self.driver.poll(&session_id).await? {
                RunState::Running | RunState::Cancelling => {
                    saw_running_or_settled = true;
                }
                RunState::Idle => {
                    if output_file.is_file() || saw_running_or_settled {
                        return Ok(session_id);
                    }
                    // 防御刚创建会话尚未转入 RUNNING 的极短时间窗假阳性
                    saw_running_or_settled = true;
                }
                RunState::Failed(reason) => {
                    return Err(format!("会话 `{session_id}` ({title}) 执行失败：{reason}"));
                }
            }
        }
    }
}

fn propagate_blocked_failures(plan: &CompiledPlan, snapshot: &mut RunSnapshot) {
    loop {
        let failed_or_skipped: BTreeSet<String> = snapshot
            .tasks
            .iter()
            .filter(|t| matches!(t.milestone, TaskMilestone::Failed | TaskMilestone::Skipped))
            .map(|t| t.task_id.clone())
            .collect();
        let mut changed = false;
        for rec in &mut snapshot.tasks {
            if rec.milestone == TaskMilestone::Pending
                && plan
                    .effective_deps
                    .get(&rec.task_id)
                    .is_some_and(|deps| deps.iter().any(|d| failed_or_skipped.contains(d)))
            {
                rec.milestone = TaskMilestone::Skipped;
                rec.error = Some("前置依赖任务失败，自动跳过".to_owned());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

fn can_overlap_early_research(
    plan: &CompiledPlan,
    task_id: &str,
    milestones: &BTreeMap<String, TaskMilestone>,
) -> bool {
    let Some(deps) = plan.effective_deps.get(task_id) else {
        return false;
    };
    if deps.is_empty() {
        return false;
    }
    let mut has_verifying = false;
    for dep in deps {
        if plan.tasks_by_id.get(dep).is_some_and(|t| t.exclusive) {
            return false;
        }
        match milestones.get(dep) {
            Some(TaskMilestone::Verifying) => has_verifying = true,
            Some(TaskMilestone::Merged) => {}
            _ => return false,
        }
    }
    has_verifying
}

async fn acquire_permit(
    sem: &Arc<Semaphore>,
    name: &str,
) -> Result<(OwnedSemaphorePermit, u64), String> {
    let start = Instant::now();
    let permit = Arc::clone(sem)
        .acquire_owned()
        .await
        .map_err(|e| format!("获取资源池 {name} 失败：{e}"))?;
    let wait_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok((permit, wait_ms))
}

async fn record_operation(
    paths: &HarnessPaths,
    state: &Arc<Mutex<SharedPipelineState>>,
    record: OperationRecord,
) {
    let mut guard = state.lock().await;
    guard.snapshot.operations.push(record);
    guard.snapshot.updated_at_ms = now_ms();
    let _ = guard.snapshot.save(paths);
}

fn build_research_prompt(
    task: &TaskSpec,
    upstream_snapshots: &[(String, PathBuf)],
    output_file: &Path,
) -> String {
    let snapshots = upstream_snapshots
        .iter()
        .map(|(id, p)| {
            format!(
                "- 上游 `{id}` 最新编码快照目录：`{}`（只读参考）",
                p.display()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "# 只读前置侦察任务：{id} — {title}\n\n\
         当前上游任务正在跑增量 CI，请提前完成只读代码侦察（**严禁修改任何工作区源文件**）：\n\
         {snapshots}\n\n\
         ## 任务需求\n{prompt}\n\n\
         ## 产出约定\n\
         请将侦察摘要以 JSON 写入 `{out}`：\n\
         ```json\n\
         {{\"target_files\": [\"...\"], \"key_contracts\": [\"...\"], \"plan_summary\": \"...\"}}\n\
         ```\n",
        id = task.id,
        title = task.title,
        prompt = task.prompt,
        out = output_file.display()
    )
}

fn build_implement_prompt(
    task: &TaskSpec,
    worktree_path: &Path,
    brief: Option<&ResearchBrief>,
    output_file: &Path,
) -> String {
    let brief_block = brief.map_or_else(String::new, |b| {
        format!(
            "\n## 前置 Research 已蒸馏摘要（直接按此切入，避免重复全量读盘）\n\
             - 目标文件：{:?}\n\
             - 关键契约：{:?}\n\
             - 实施要点：{}\n",
            b.target_files, b.key_contracts, b.plan_summary
        )
    });
    format!(
        "# 实现任务：{id} — {title}\n\n\
         - 目标隔离 Worktree（所有文件读写与 git 提交必须在此目录内进行）：`{wt}`\n\
         - 架构铁律：正式发版前**零向后兼容胶水**，按当下最优架构一步重构到位并同步调用点；拒绝防御性补丁，核心行为配齐单测。\n\
         - Harness 会在会话结束后自动使用独立温编译槽执行增量 CI，会话内无需跑全量 `--workspace` 测试。\n\
         {brief_block}\n\
         ## 任务规格\n{prompt}\n\n\
         ## 完成收口\n\
         在 `{wt}` 提交代码变更，并将简要结果写入 `{out}`：`{{\"status\": \"completed\"}}`。\n",
        id = task.id,
        title = task.title,
        wt = worktree_path.display(),
        prompt = task.prompt,
        out = output_file.display()
    )
}

fn build_fix_ci_prompt(
    task: &TaskSpec,
    worktree_path: &Path,
    distilled_error: &str,
    output_file: &Path,
) -> String {
    format!(
        "# 增量 CI 修复：{id} — {title}\n\n\
         - 目标 Worktree：`{wt}`\n\
         - 请从根因修复以下门禁失败（不要加掩盖错误的兼容或防御胶水），修复后写入 `{out}`：`{{\"status\": \"fixed\"}}`。\n\n\
         ## 提纯报错摘要\n```text\n{distilled_error}\n```\n",
        id = task.id,
        title = task.title,
        wt = worktree_path.display(),
        out = output_file.display()
    )
}

fn build_review_prompt(
    task: &TaskSpec,
    worktree_path: &Path,
    diff: &str,
    output_file: &Path,
) -> String {
    let max_inline = 24_000;
    let inline_diff = if diff.len() > max_inline {
        let mut cut = max_inline;
        while !diff.is_char_boundary(cut) {
            cut = cut.saturating_sub(1);
        }
        format!(
            "{}\n... [Diff 超长已截断，可在 `{}` 按需只读查看具体文件]",
            &diff[..cut],
            worktree_path.display()
        )
    } else {
        diff.to_owned()
    };
    format!(
        "# 净室静态代码审查（只读，严禁修改仓库源文件）：{id} — {title}\n\n\
         - 被审 Worktree：`{wt}`\n\
         - 聚焦两件事（拒绝吹毛求疵的风格挑刺）：\n\
           1. 真实功能缺陷、并发竞态、边界遗漏或缺失的核心单测；\n\
           2. 为少改代码硬凑的向后兼容胶水、旧签名转发或过度防御性垃圾代码。\n\n\
         ## 任务意图\n{prompt}\n\n\
         ## 变更 Diff\n```diff\n{inline_diff}\n```\n\n\
         ## 审查输出（必须写入 `{out}`）\n\
         ```json\n\
         {{\n\
           \"verdict\": \"approve\" | \"request_changes\",\n\
           \"findings\": [\n\
             {{\n\
               \"id\": \"F-1\",\n\
               \"severity\": \"blocking\" | \"suggestion\",\n\
               \"pattern_tag\": \"defensive-glue | race-condition | missing-invariant | ...\",\n\
               \"files\": [\"path/to/file\"],\n\
               \"problem\": \"具体缺陷\",\n\
               \"actionable_fix\": \"可落地的根因重构改法\"\n\
             }}\n\
           ]\n\
         }}\n\
         ```\n",
        id = task.id,
        title = task.title,
        wt = worktree_path.display(),
        prompt = task.prompt,
        out = output_file.display()
    )
}

fn build_refine_prompt(
    task: &TaskSpec,
    worktree_path: &Path,
    findings: &[ReviewFinding],
    output_file: &Path,
) -> String {
    let findings_json = serde_json::to_string_pretty(findings).unwrap_or_default();
    format!(
        "# 审查意见自主收敛（Refine）：{id} — {title}\n\n\
         - 目标 Worktree：`{wt}`\n\
         - 处理准则：\n\
           - 若属误报或低价值挑刺：无需改代码，`disposition` 填 `\"dismissed\"` 并写明 `reason`；\n\
           - 若属真问题：优先通过**收紧类型建模 / 收敛单一真相源 / 补核心单测**从根因消灭，禁止叠防御补丁，`disposition` 填 `\"fixed\"`。\n\n\
         ## 待处理审查项\n```json\n{findings_json}\n```\n\n\
         ## 输出格式（写入 `{out}`，确认修复项将自动沉淀至 `.harness/ledger.jsonl`）\n\
         ```json\n\
         {{\n\
           \"resolutions\": [\n\
             {{\n\
               \"finding_id\": \"F-1\",\n\
               \"disposition\": \"fixed\" | \"dismissed\",\n\
               \"pattern_tag\": \"...\",\n\
               \"summary\": \"问题简述\",\n\
               \"root_cause_fix\": \"根因重构方式\",\n\
               \"reason\": \"若 dismissed 写明理由\",\n\
               \"files\": [\"...\"]\n\
             }}\n\
           ]\n\
         }}\n\
         ```\n",
        id = task.id,
        title = task.title,
        wt = worktree_path.display(),
        out = output_file.display()
    )
}

fn build_conflict_prompt(
    task: &TaskSpec,
    worktree_path: &Path,
    conflicted_files: &[String],
    details: &str,
    output_file: &Path,
) -> String {
    format!(
        "# 变基冲突自动消解：{id} — {title}\n\n\
         - 目标 Worktree：`{wt}`\n\
         - 冲突文件：{conflicted_files:?}\n\
         - Git 输出：\n```text\n{details}\n```\n\
         请解决上述文件中的冲突标记并 `git add`（无需保留旧兼容分支，按最新架构统一整合），完成后写入 `{out}`：`{{\"status\": \"resolved\"}}`。\n",
        id = task.id,
        title = task.title,
        wt = worktree_path.display(),
        out = output_file.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci::{CiFuture, CiOutcome};
    use crate::driver::BoxFuture;
    use crate::plan::{LedgerEntry, PlanSpec, read_jsonl};
    use crate::worktree::run_git;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn setup_git_repo(dir: &Path) {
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
        fs::write(dir.join(".gitignore"), ".harness/\n").unwrap();
        fs::write(dir.join("base.txt"), "init\n").unwrap();
        run_git(dir, &["add", "."]).await.unwrap();
        run_git(dir, &["commit", "-m", "init"]).await.unwrap();
    }

    #[derive(Debug)]
    struct ScriptedDriver {
        counter: AtomicUsize,
        emit_review_finding_once: AtomicUsize,
    }

    impl AgentDriver for ScriptedDriver {
        fn launch(&self, spec: LaunchSpec) -> BoxFuture<'_, Result<String, String>> {
            let idx = self.counter.fetch_add(1, Ordering::SeqCst);
            let sid = format!("sess-{idx}");
            Box::pin(async move {
                if spec.title.starts_with("[Research]") {
                    let brief = serde_json::json!({
                        "target_files": ["a.txt"],
                        "key_contracts": ["clean-contract"],
                        "plan_summary": "pre-researched while upstream in CI"
                    });
                    fs::write(&spec.output_file, serde_json::to_vec(&brief).unwrap()).unwrap();
                } else if spec.title.starts_with("[Implement]") {
                    let fname = format!(
                        "{}.txt",
                        spec.tags
                            .iter()
                            .find_map(|t| t.strip_prefix("task:"))
                            .unwrap_or("out")
                    );
                    fs::write(
                        spec.cwd.join(fname),
                        format!("implemented by {}\n", spec.title),
                    )
                    .unwrap();
                    fs::write(&spec.output_file, br#"{"status":"completed"}"#).unwrap();
                } else if spec.title.starts_with("[Review") {
                    let body = if spec.title.contains("t1")
                        && self.emit_review_finding_once.fetch_add(1, Ordering::SeqCst) == 0
                    {
                        serde_json::json!({
                            "verdict": "request_changes",
                            "findings": [{
                                "id": "F-1",
                                "severity": "blocking",
                                "pattern_tag": "defensive-glue",
                                "files": ["t1.txt"],
                                "problem": "冗余兼容层",
                                "actionable_fix": "直接移除旧签名包装"
                            }]
                        })
                    } else {
                        serde_json::json!({ "verdict": "approve", "findings": [] })
                    };
                    fs::write(&spec.output_file, serde_json::to_vec(&body).unwrap()).unwrap();
                } else if spec.title.starts_with("[Refine") {
                    fs::write(spec.cwd.join("t1.txt"), "refined clean root cause\n").unwrap();
                    let body = serde_json::json!({
                        "resolutions": [{
                            "finding_id": "F-1",
                            "disposition": "fixed",
                            "pattern_tag": "defensive-glue",
                            "summary": "移除兼容包装",
                            "root_cause_fix": "直接收敛到单一结构体",
                            "files": ["t1.txt"]
                        }]
                    });
                    fs::write(&spec.output_file, serde_json::to_vec(&body).unwrap()).unwrap();
                }
                Ok(sid)
            })
        }

        fn poll(&self, _session_id: &str) -> BoxFuture<'_, Result<RunState, String>> {
            Box::pin(async { Ok(RunState::Idle) })
        }

        fn cancel(&self, _session_id: &str) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[derive(Debug)]
    struct DelayedCiRunner {
        delay_ms: u64,
    }

    impl CiRunner for DelayedCiRunner {
        fn run_ci<'a>(
            &'a self,
            _worktree_path: &'a Path,
            _changed_files: &'a [String],
        ) -> CiFuture<'a, Result<CiOutcome, String>> {
            let d = self.delay_ms;
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(d)).await;
                Ok(CiOutcome {
                    passed: true,
                    slot_wait_ms: 0,
                    raw_log: "all checks green".to_owned(),
                    distilled_error: None,
                })
            })
        }
    }

    #[tokio::test]
    async fn pipelines_ci_with_downstream_research_and_records_review_ledger() {
        let tmp = tempfile::tempdir().unwrap();
        setup_git_repo(tmp.path()).await;
        let paths = HarnessPaths::new(tmp.path());

        let plan = PlanSpec::from_toml_str(
            r#"
            id = "pipe-test"
            title = "操作级重叠与审查闭环测试"
            base_branch = "main"

            [[tasks]]
            id = "t1"
            title = "上游任务"
            prompt = "实现 t1"

            [[tasks]]
            id = "t2"
            title = "下游依赖任务"
            prompt = "基于 t1 实现 t2"
            depends_on = ["t1"]
            "#,
        )
        .unwrap();

        let cfg = HarnessConfig {
            llm_slots: 1, // 仅 1 个 LlmSlot，验证 t1 进入慢 CI 释放 LlmSlot 后 t2 立即重叠启动 Research！
            poll_interval_ms: 10,
            ..HarnessConfig::default()
        };

        let pools = ResourcePools::from_config(&paths, &cfg).unwrap();
        let driver = Arc::new(ScriptedDriver {
            counter: AtomicUsize::new(1),
            emit_review_finding_once: AtomicUsize::new(0),
        });
        let ci = Arc::new(DelayedCiRunner { delay_ms: 120 });

        let engine = PipelineEngine::with_ci_runner(paths.clone(), cfg, pools, driver, ci);
        let snap = engine.execute_plan(&plan).await.unwrap();

        assert_eq!(snap.status, RunOverallStatus::Succeeded);
        let t2_rec = snap.tasks.iter().find(|t| t.task_id == "t2").unwrap();
        // t1 进入 120ms CI 期间释放了唯一的 LlmSlot，t2 应当抢先完成了重叠 Research（而非折叠）！
        assert!(
            !t2_rec.folded_research,
            "预期 t2 在 t1 CI 期间重叠执行 Research，实际：{snap:#?}"
        );
        assert!(
            snap.operations
                .iter()
                .any(|op| op.task_id == "t2" && op.kind == OperationKind::Research)
        );

        // 核验主分支快进合入与 ledger.jsonl 根因沉淀
        assert_eq!(
            fs::read_to_string(tmp.path().join("t1.txt")).unwrap(),
            "refined clean root cause\n"
        );
        assert!(tmp.path().join("t2.txt").is_file());

        let ledger: Vec<LedgerEntry> = read_jsonl(&paths.ledger_file()).unwrap();
        assert_eq!(ledger.len(), 1);
        assert_eq!(ledger[0].pattern_tag, "defensive-glue");
    }
}
