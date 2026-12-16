//! `xtask` Harness 端到端集成测试：
//! 1. 并行 Worktree + 变基冲突自动消解 + `exclusive = true` 大重构屏障 + `Research+Implement` 自动折叠；
//! 2. `evolve` 6 维取证、独立 Worktree 自更新过 CI/反膨胀 Review、上轮实验核验、`decisions.md` 升级与水位线零 Token 快退；
//! 3. `CliProcessDriver` 真实子进程生命周期与同构轨迹采集。
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use xtask::ci::{CiFuture, CiOutcome, CiRunner};
use xtask::driver::{AgentDriver, BoxFuture, CliProcessDriver, LaunchSpec, RunState};
use xtask::evolve::{EvolveOptions, EvolveRunReport, run_evolve};
use xtask::plan::{
    CliDriverConfig, EvolutionEntry, EvolutionOutcome, HarnessConfig, HarnessMeta, HarnessPaths,
    OperationKind, PlanSpec, RunOverallStatus, TaskMilestone, append_jsonl, read_jsonl,
};
use xtask::scheduler::{PipelineEngine, ResourcePools};
use xtask::trace::{SessionTrace, parse_transcript_file};
use xtask::worktree::run_git;

async fn init_git_repo(dir: &Path) {
    run_git(dir, &["init", "-b", "main"]).await.unwrap();
    run_git(dir, &["config", "user.email", "harness@zach.local"])
        .await
        .unwrap();
    run_git(dir, &["config", "user.name", "Harness Test"])
        .await
        .unwrap();
    run_git(dir, &["config", "core.autocrlf", "false"])
        .await
        .unwrap();
    fs::write(dir.join(".gitignore"), ".harness/\nnode_modules/\n").unwrap();
    fs::write(dir.join("shared.txt"), "line-0\n").unwrap();
    run_git(dir, &["add", "."]).await.unwrap();
    run_git(dir, &["commit", "-m", "init"]).await.unwrap();
}

#[derive(Debug)]
struct GreenCiRunner;

impl CiRunner for GreenCiRunner {
    fn run_ci<'a>(
        &'a self,
        _worktree_path: &'a Path,
        _changed_files: &'a [String],
    ) -> CiFuture<'a, Result<CiOutcome, String>> {
        Box::pin(async {
            Ok(CiOutcome {
                passed: true,
                slot_wait_ms: 0,
                raw_log: "ok".to_owned(),
                distilled_error: None,
            })
        })
    }
}

#[derive(Debug)]
struct BarrierAndConflictDriver {
    next_id: AtomicUsize,
}

impl AgentDriver for BarrierAndConflictDriver {
    fn launch(&self, spec: LaunchSpec) -> BoxFuture<'_, Result<String, String>> {
        let sid = format!("s-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        Box::pin(async move {
            let task_id = spec
                .tags
                .iter()
                .find_map(|t| t.strip_prefix("task:"))
                .unwrap_or("")
                .to_owned();

            if spec.title.starts_with("[Implement]") {
                match task_id.as_str() {
                    "t1" => {
                        fs::write(spec.cwd.join("shared.txt"), "from-t1\n").unwrap();
                    }
                    "t2" => {
                        // 与 t1 修改同一行，制造真实 git rebase 冲突以检验 ResolveConflict 自动消解！
                        fs::write(spec.cwd.join("shared.txt"), "from-t2\n").unwrap();
                    }
                    "t3-exclusive" => {
                        // 此时 t1 与 t2 必须已合入并解决完冲突
                        let merged = fs::read_to_string(spec.cwd.join("shared.txt")).unwrap();
                        assert_eq!(merged, "from-t1+from-t2\n");
                        fs::write(spec.cwd.join("shared.txt"), "refactored-v2\n").unwrap();
                    }
                    "t4" => {
                        let post_refactor =
                            fs::read_to_string(spec.cwd.join("shared.txt")).unwrap();
                        assert_eq!(post_refactor, "refactored-v2\n");
                        fs::write(spec.cwd.join("t4.txt"), "built-on-v2\n").unwrap();
                    }
                    _ => {}
                }
                fs::write(&spec.output_file, br#"{"status":"completed"}"#).unwrap();
            } else if spec.title.starts_with("[ResolveConflict]") {
                fs::write(spec.cwd.join("shared.txt"), "from-t1+from-t2\n").unwrap();
                fs::write(&spec.output_file, br#"{"status":"resolved"}"#).unwrap();
            } else if spec.title.starts_with("[Review") {
                fs::write(&spec.output_file, br#"{"verdict":"approve","findings":[]}"#).unwrap();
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

#[tokio::test]
async fn exclusive_barrier_conflict_resolution_and_folded_implement_work_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    init_git_repo(tmp.path()).await;
    let paths = HarnessPaths::new(tmp.path());

    let plan = PlanSpec::from_toml_str(
        r#"
        id = "e2e-barrier"
        title = "并行冲突消解 + 独占重构屏障 + 后续扇出折叠"
        base_branch = "main"

        [[tasks]]
        id = "t1"
        title = "并行任务 1"
        prompt = "修改 shared.txt"

        [[tasks]]
        id = "t2"
        title = "并行任务 2"
        prompt = "同样修改 shared.txt"

        [[tasks]]
        id = "t3-exclusive"
        title = "跨模块零兼容重构"
        prompt = "统一重构 shared.txt"
        exclusive = true

        [[tasks]]
        id = "t4"
        title = "重构后新特性"
        prompt = "在重构基线上新增 t4.txt"
        "#,
    )
    .unwrap();

    let cfg = HarnessConfig {
        llm_slots: 3,
        poll_interval_ms: 10,
        ..HarnessConfig::default()
    };

    let pools = ResourcePools::from_config(&paths, &cfg).unwrap();
    let driver = Arc::new(BarrierAndConflictDriver {
        next_id: AtomicUsize::new(1),
    });
    let engine = PipelineEngine::with_ci_runner(paths, cfg, pools, driver, Arc::new(GreenCiRunner));

    let snap = engine.execute_plan(&plan).await.unwrap();
    assert_eq!(snap.status, RunOverallStatus::Succeeded, "{snap:#?}");
    assert!(
        snap.tasks
            .iter()
            .all(|t| t.milestone == TaskMilestone::Merged)
    );
    assert!(
        snap.operations
            .iter()
            .any(|op| op.kind == OperationKind::ResolveConflict && op.succeeded),
        "预期触发并自动消解了并行变基冲突"
    );
    // t3-exclusive 是 exclusive 屏障，t4 不能在 t3 跑 CI 时提前 Research，合入后直接折叠为单次 ImplementFolded 会话
    let t4 = snap.tasks.iter().find(|t| t.task_id == "t4").unwrap();
    assert!(t4.folded_research);

    assert_eq!(
        fs::read_to_string(tmp.path().join("shared.txt")).unwrap(),
        "refactored-v2\n"
    );
    assert_eq!(
        fs::read_to_string(tmp.path().join("t4.txt")).unwrap(),
        "built-on-v2\n"
    );
}

#[derive(Debug)]
struct EvolveTestDriver {
    trace_file: PathBuf,
}

impl AgentDriver for EvolveTestDriver {
    fn launch(&self, spec: LaunchSpec) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            if spec.title.starts_with("[Evolve]") {
                fs::write(spec.cwd.join("harness_tuned.txt"), "distilled prompt v2\n").unwrap();
                let out = serde_json::json!({
                    "evidence": "step_index=2 重复读取 Cargo.lock",
                    "hypothesis": "内联变更摘要可消除重复读盘",
                    "changes": ["harness_tuned.txt"],
                    "target_metric": "avg_task_tokens",
                    "previous_experiment_outcome": "validated",
                    "decisions_for_human": ["是否将默认模型从 flash 统一切换为 pro？"]
                });
                fs::write(&spec.output_file, serde_json::to_vec(&out).unwrap()).unwrap();
            } else if spec.title.starts_with("[Evolve Review]") {
                fs::write(&spec.output_file, br#"{"verdict":"approve","findings":[]}"#).unwrap();
            }
            Ok("evo-sess-1".to_owned())
        })
    }

    fn poll(&self, _session_id: &str) -> BoxFuture<'_, Result<RunState, String>> {
        Box::pin(async { Ok(RunState::Idle) })
    }

    fn cancel(&self, _session_id: &str) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn collect_recent_traces(
        &self,
        since_ms: i64,
    ) -> BoxFuture<'_, Result<Vec<SessionTrace>, String>> {
        let tf = self.trace_file.clone();
        Box::pin(async move {
            let trace = parse_transcript_file("sample-conv", &tf, true)?;
            if trace.finished_at_ms.unwrap_or(0) > since_ms {
                Ok(vec![trace])
            } else {
                Ok(Vec::new())
            }
        })
    }
}

#[tokio::test]
async fn evolve_pipeline_verifies_prior_experiment_merges_and_advances_watermark() {
    let tmp = tempfile::tempdir().unwrap();
    init_git_repo(tmp.path()).await;
    let paths = HarnessPaths::new(tmp.path());

    // 预置上一轮 Pending 进化实验记录
    append_jsonl(
        &paths.evolution_log_file(),
        &EvolutionEntry {
            timestamp_ms: 100,
            commit: Some("oldsha".to_owned()),
            evidence: "prior evidence".to_owned(),
            hypothesis: "prior hypothesis".to_owned(),
            changes: vec!["ci.rs".to_owned()],
            target_metric: "avg_task_duration_ms".to_owned(),
            outcome: EvolutionOutcome::Pending,
        },
    )
    .unwrap();

    // 写入一条真实感 transcript.jsonl（时间戳为 2026-12-16）
    let tf = tmp.path().join("sample_transcript.jsonl");
    fs::write(
        &tf,
        r##"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-12-16T01:00:00Z","content":"# 实现任务：t1 — Demo"}
{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-16T01:00:05Z","input_tokens":5000,"cache_read_tokens":15000,"output_tokens":400,"tool_calls":[{"name":"read_file","args":{"Path":"Cargo.lock"}}]}"##,
    )
    .unwrap();

    let cfg = HarnessConfig {
        poll_interval_ms: 10,
        ..HarnessConfig::default()
    };
    let driver = Arc::new(EvolveTestDriver { trace_file: tf });

    let report = run_evolve(
        &paths,
        &cfg,
        Arc::clone(&driver) as Arc<dyn AgentDriver>,
        Some(Arc::new(GreenCiRunner)),
        &EvolveOptions::default(),
    )
    .await
    .unwrap();

    match report {
        EvolveRunReport::Completed {
            digest_path,
            merged_commit,
            escalated_decisions,
        } => {
            assert!(digest_path.is_file());
            assert!(merged_commit.is_some());
            assert_eq!(escalated_decisions, 1);
        }
        other => panic!("预期进化完成，实际：{other:?}"),
    }

    // 改动已快进合入 main，decisions.md 已写入，evolution_log 上轮已更新为 Validated
    assert!(tmp.path().join("harness_tuned.txt").is_file());
    let decisions = fs::read_to_string(paths.decisions_file()).unwrap();
    assert!(decisions.contains("是否将默认模型从 flash 统一切换为 pro？"));

    let evo_entries: Vec<EvolutionEntry> = read_jsonl(&paths.evolution_log_file()).unwrap();
    assert_eq!(evo_entries.len(), 2);
    assert_eq!(evo_entries[0].outcome, EvolutionOutcome::Validated);
    assert_eq!(evo_entries[1].outcome, EvolutionOutcome::Pending);

    let meta = HarnessMeta::load_or_default(&paths).unwrap();
    assert!(meta.last_evolve_at_ms > 0);
    assert!(meta.baseline_metrics.is_some());

    // 紧接着再次触发 evolve：由于水位线已推进且无新会话，必须 0 Token 静默秒退！
    let second = run_evolve(
        &paths,
        &cfg,
        driver,
        Some(Arc::new(GreenCiRunner)),
        &EvolveOptions::default(),
    )
    .await
    .unwrap();
    assert!(matches!(second, EvolveRunReport::SkippedEmpty { .. }));
}

#[tokio::test]
async fn cli_process_driver_runs_subprocess_and_collects_jsonl_traces() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HarnessPaths::new(tmp.path());

    let (program, args) = if cfg!(windows) {
        (
            "powershell".to_owned(),
            vec![
                "-NoProfile".to_owned(),
                "-Command".to_owned(),
                r#"Set-Content -Path $env:HARNESS_OUTPUT_FILE -Value '{"status":"ok"}'; Write-Output '{"step_index":0,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":100,"cache_read_tokens":300,"output_tokens":50}'"#.to_owned(),
            ],
        )
    } else {
        (
            "sh".to_owned(),
            vec![
                "-c".to_owned(),
                r#"printf '{"status":"ok"}' > "$HARNESS_OUTPUT_FILE"; printf '{"step_index":0,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":100,"cache_read_tokens":300,"output_tokens":50}\n'"#.to_owned(),
            ],
        )
    };

    let driver = CliProcessDriver::new(
        paths,
        CliDriverConfig {
            program,
            args,
            trace_dir: None,
        },
    )
    .unwrap();

    let out_file = tmp.path().join("output.json");
    let sid = driver
        .launch(LaunchSpec {
            title: "CLI Smoke".to_owned(),
            prompt: "hello".to_owned(),
            cwd: tmp.path().to_path_buf(),
            prompt_file: tmp.path().join("prompt.md"),
            output_file: out_file.clone(),
            model: None,
            tags: Vec::new(),
        })
        .await
        .unwrap();

    for _ in 0..100 {
        if driver.poll(&sid).await.unwrap() == RunState::Idle {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(driver.poll(&sid).await.unwrap(), RunState::Idle);
    assert!(out_file.is_file());

    let traces = driver.collect_recent_traces(0).await.unwrap();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].total_tokens(), 450);
}
