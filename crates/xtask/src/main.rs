//! `cargo xtask` CLI 入口：`init` / `run` / `evolve` / `daemon` / `schedule` / `status` / `ledger`。

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use xtask::driver::{build_driver, refresh_or_load_agy_endpoint};
use xtask::evolve::{
    EvolveOptions, EvolveRunReport, ScheduleAction, manage_os_schedule, run_daemon, run_evolve,
};
use xtask::plan::{
    EvolutionEntry, HarnessConfig, HarnessMeta, HarnessPaths, LedgerEntry, PlanSpec,
    RunOverallStatus, RunSnapshot, read_jsonl,
};
use xtask::scheduler::PipelineEngine;

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Help,
    Init,
    Run {
        plan: String,
        dry_run: bool,
    },
    Evolve {
        digest_only: bool,
        since_ms: Option<i64>,
        base_branch: Option<String>,
    },
    Daemon,
    Schedule {
        action: ScheduleAction,
        at: Option<String>,
        dry_run: bool,
    },
    Status {
        run_id: Option<String>,
    },
    Ledger {
        tag: Option<String>,
        limit: usize,
    },
}

fn out_ln(msg: &str) {
    let mut handle = io::stdout().lock();
    let _ = writeln!(handle, "{msg}");
}

fn err_ln(msg: &str) {
    let mut handle = io::stderr().lock();
    let _ = writeln!(handle, "{msg}");
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match parse_cli_args(&args) {
        Ok(c) => c,
        Err(msg) => {
            err_ln(&format!("参数错误：{msg}\n"));
            out_ln(USAGE);
            return ExitCode::FAILURE;
        }
    };

    let paths = HarnessPaths::new(workspace_root());
    // 每次在 Antigravity 内调用 xtask 时自动刷新本地端点缓存，供 daemon / OS 定时任务复用。
    let _ = refresh_or_load_agy_endpoint(&paths);

    if let Err(err) = dispatch(cmd, &paths).await {
        err_ln(&format!("[xtask error] {err}"));
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn dispatch(cmd: CliCommand, paths: &HarnessPaths) -> Result<(), String> {
    match cmd {
        CliCommand::Help => {
            out_ln(USAGE);
            Ok(())
        }
        CliCommand::Init => cmd_init(paths),
        CliCommand::Run { plan, dry_run } => cmd_run(paths, &plan, dry_run).await,
        CliCommand::Evolve {
            digest_only,
            since_ms,
            base_branch,
        } => cmd_evolve(paths, digest_only, since_ms, base_branch).await,
        CliCommand::Daemon => {
            let config = HarnessConfig::load_or_default(paths)?;
            let driver = build_driver(paths, &config)?;
            run_daemon(paths, &config, driver, out_ln).await
        }
        CliCommand::Schedule {
            action,
            at,
            dry_run,
        } => {
            let config = HarnessConfig::load_or_default(paths)?;
            let hh_mm = at.as_deref().unwrap_or(&config.evolve_daily_at);
            let msg = manage_os_schedule(paths, action, hh_mm, dry_run)?;
            out_ln(&msg);
            Ok(())
        }
        CliCommand::Status { run_id } => cmd_status(paths, run_id.as_deref()),
        CliCommand::Ledger { tag, limit } => cmd_ledger(paths, tag.as_deref(), limit),
    }
}

fn cmd_init(paths: &HarnessPaths) -> Result<(), String> {
    fs::create_dir_all(paths.plans_dir())
        .map_err(|e| format!("创建 {} 失败：{e}", paths.plans_dir().display()))?;
    fs::create_dir_all(paths.runtime_dir())
        .map_err(|e| format!("创建 {} 失败：{e}", paths.runtime_dir().display()))?;

    let cfg_path = paths.config_file();
    if !cfg_path.is_file() {
        let default_toml = toml::to_string_pretty(&HarnessConfig::default())
            .map_err(|e| format!("序列化默认 config.toml 失败：{e}"))?;
        fs::write(&cfg_path, default_toml)
            .map_err(|e| format!("写入 {} 失败：{e}", cfg_path.display()))?;
        out_ln(&format!("已初始化配置文件：{}", cfg_path.display()));
    } else {
        let _ = HarnessConfig::load_or_default(paths)?;
        out_ln(&format!("配置文件校验通过：{}", cfg_path.display()));
    }

    match refresh_or_load_agy_endpoint(paths) {
        Some(ep) => out_ln(&format!(
            "Antigravity 端点已就绪：{} (project_id={:?})",
            ep.ls_address, ep.project_id
        )),
        None => out_ln(
            "当前未检测到 ANTIGRAVITY_LS_ADDRESS 环境变量（可在 Antigravity 内运行以缓存，或在 config.toml 切换 driver = \"cli\"）。",
        ),
    }
    Ok(())
}

async fn cmd_run(paths: &HarnessPaths, plan_arg: &str, dry_run: bool) -> Result<(), String> {
    let plan_path = paths.resolve_plan_path(plan_arg);
    let compiled = PlanSpec::from_file(&plan_path)?;
    out_ln(&format!(
        "Plan `{}` — {} (base_branch={}, tasks={})",
        compiled.spec.id,
        compiled.spec.title,
        compiled.spec.base_branch,
        compiled.spec.tasks.len()
    ));

    for (idx, wave) in compiled.waves().iter().enumerate() {
        let labels: Vec<String> = wave
            .iter()
            .map(|id| {
                if compiled.tasks_by_id.get(id).is_some_and(|t| t.exclusive) {
                    format!("{id} [EXCLUSIVE 屏障]")
                } else {
                    id.clone()
                }
            })
            .collect();
        out_ln(&format!("  Wave {}: {}", idx + 1, labels.join(", ")));
    }

    if dry_run {
        out_ln("[dry-run] 拓扑与屏障校验通过，未启动执行。");
        return Ok(());
    }

    let config = HarnessConfig::load_or_default(paths)?;
    let driver = build_driver(paths, &config)?;
    let engine = PipelineEngine::new(paths.clone(), config, driver)?;
    let snap = engine.execute_plan(&compiled).await?;
    out_ln(&format!(
        "Run `{}` 完成：status={:?}，快照：{}",
        snap.run_id,
        snap.status,
        paths.run_dir(&snap.run_id).join("state.json").display()
    ));
    if snap.status != RunOverallStatus::Succeeded {
        return Err(format!(
            "Plan `{}` 执行存在失败任务，详见 state.json",
            compiled.spec.id
        ));
    }
    Ok(())
}

async fn cmd_evolve(
    paths: &HarnessPaths,
    digest_only: bool,
    since_ms: Option<i64>,
    base_branch: Option<String>,
) -> Result<(), String> {
    let config = HarnessConfig::load_or_default(paths)?;
    let driver = build_driver(paths, &config)?;
    let report = run_evolve(
        paths,
        &config,
        driver,
        None,
        &EvolveOptions {
            digest_only,
            since_override_ms: since_ms,
            base_branch_override: base_branch,
        },
    )
    .await?;

    match report {
        EvolveRunReport::BusyLocked { pid } => {
            out_ln(&format!("进化锁已被进程 PID={pid} 持有，本次安全跳过。"));
        }
        EvolveRunReport::SkippedEmpty { since_ms: s } => {
            out_ln(&format!(
                "自水位线 {s} 以来无新增本地会话轨迹或账本记录，0 Token 毫秒级退出。"
            ));
        }
        EvolveRunReport::DigestOnly {
            digest_path,
            digest,
        } => {
            let t = &digest.anomaly_totals;
            out_ln(&format!(
                "6 维轨迹体检报告已输出：{}\n  sessions={}, verdict={}, totals: guidance_violations={}, retry_thrash={}, flow_stalls={}, intra_dup_reads={}, context_bloat={} (每维保留 Top-25 最高优锚点)",
                digest_path.display(),
                digest.session_count,
                digest.evolution_comparison.verdict,
                t.guidance_violations,
                t.retry_thrash,
                t.flow_stalls,
                t.intra_session_repeats,
                t.context_bloat,
            ));
        }
        EvolveRunReport::Completed {
            digest_path,
            merged_commit,
            escalated_decisions,
        } => {
            out_ln(&format!(
                "自我进化闭环完成：\n  体检报告：{}\n  合入 Commit：{:?}\n  待人工拍板议题：{} 条",
                digest_path.display(),
                merged_commit,
                escalated_decisions
            ));
        }
    }
    Ok(())
}

fn cmd_status(paths: &HarnessPaths, run_id: Option<&str>) -> Result<(), String> {
    let config = HarnessConfig::load_or_default(paths)?;
    let meta = HarnessMeta::load_or_default(paths)?;
    out_ln(&format!(
        "=== zach-agent Harness 状态 ===\n  Driver: {:?} | 槽位: LLM={} RustBuild={} Frontend={} Merge=1 | 每日进化: {}",
        config.driver,
        config.llm_slots,
        config.rust_build_slots,
        config.frontend_slots,
        config.evolve_daily_at
    ));
    out_ln(&format!(
        "  上次进化水位线: last_evolve_at_ms={} | commit={:?}",
        meta.last_evolve_at_ms, meta.last_evolve_commit
    ));
    if let Some(ep) = refresh_or_load_agy_endpoint(paths) {
        out_ln(&format!(
            "  Antigravity 端点: {} (project={:?})",
            ep.ls_address, ep.project_id
        ));
    }

    if let Some(target_run) = run_id {
        let state_file = paths.run_dir(target_run).join("state.json");
        let snap = RunSnapshot::load(&state_file)?;
        print_run_summary(&snap);
    } else if let Some(latest) = find_latest_run(paths) {
        print_run_summary(&latest);
    }

    if paths.decisions_file().is_file() {
        let text = fs::read_to_string(paths.decisions_file()).unwrap_or_default();
        let pending = text
            .lines()
            .filter(|l| l.trim_start().starts_with("- [ ]"))
            .count();
        out_ln(&format!(
            "  待拍板议题 (.harness/decisions.md): {pending} 项"
        ));
    }
    Ok(())
}

fn print_run_summary(snap: &RunSnapshot) {
    out_ln(&format!(
        "  Run `{}` (plan={}, status={:?}, tasks={}, ops={}):",
        snap.run_id,
        snap.plan_id,
        snap.status,
        snap.tasks.len(),
        snap.operations.len()
    ));
    for t in &snap.tasks {
        out_ln(&format!(
            "    - {}: {:?} (folded={}, ci_fix={}, review={})",
            t.task_id, t.milestone, t.folded_research, t.ci_fix_rounds, t.review_rounds
        ));
    }
}

fn find_latest_run(paths: &HarnessPaths) -> Option<RunSnapshot> {
    let entries = fs::read_dir(paths.runs_dir()).ok()?;
    entries
        .flatten()
        .filter_map(|e| RunSnapshot::load(&e.path().join("state.json")).ok())
        .max_by_key(|s| s.updated_at_ms)
}

fn cmd_ledger(paths: &HarnessPaths, tag_filter: Option<&str>, limit: usize) -> Result<(), String> {
    let entries: Vec<LedgerEntry> = read_jsonl(&paths.ledger_file())?;
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for item in &entries {
        *counts.entry(item.pattern_tag.as_str()).or_insert(0) += 1;
    }

    out_ln(&format!("=== 代码问题账本 (共 {} 条) ===", entries.len()));
    for (tag, cnt) in &counts {
        out_ln(&format!("  [{tag}]: {cnt} 次"));
    }

    let filtered: Vec<&LedgerEntry> = entries
        .iter()
        .rev()
        .filter(|e| tag_filter.is_none_or(|f| e.pattern_tag == f))
        .take(limit)
        .collect();
    for item in filtered {
        out_ln(&format!(
            "  - [{}] task={} | {} -> 根因改法: {}",
            item.pattern_tag, item.task_id, item.summary, item.root_cause_fix
        ));
    }

    let evolutions: Vec<EvolutionEntry> = read_jsonl(&paths.evolution_log_file())?;
    if !evolutions.is_empty() {
        out_ln(&format!(
            "\n=== 最近进化实验记录 (共 {} 条) ===",
            evolutions.len()
        ));
        for evo in evolutions.iter().rev().take(5) {
            out_ln(&format!(
                "  - outcome={:?} commit={:?} metric={} | 假设: {}",
                evo.outcome, evo.commit, evo.target_metric, evo.hypothesis
            ));
        }
    }
    Ok(())
}

fn parse_cli_args(args: &[String]) -> Result<CliCommand, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Ok(CliCommand::Help);
    };
    let rest = &args[1..];
    match sub {
        "-h" | "--help" | "help" => Ok(CliCommand::Help),
        "init" => Ok(CliCommand::Init),
        "daemon" => Ok(CliCommand::Daemon),
        "run" => parse_run_args(rest),
        "evolve" => parse_evolve_args(rest),
        "schedule" => parse_schedule_args(rest),
        "status" => parse_status_args(rest),
        "ledger" => parse_ledger_args(rest),
        other => Err(format!("未知子命令 `{other}`")),
    }
}

fn parse_run_args(args: &[String]) -> Result<CliCommand, String> {
    let mut plan = None;
    let mut dry_run = false;
    for arg in args {
        if arg == "--dry-run" {
            dry_run = true;
        } else if !arg.starts_with('-') && plan.is_none() {
            plan = Some(arg.clone());
        } else {
            return Err(format!("无法识别的 run 参数 `{arg}`"));
        }
    }
    let plan =
        plan.ok_or_else(|| "用法：cargo xtask run <plan-id-or-path> [--dry-run]".to_owned())?;
    Ok(CliCommand::Run { plan, dry_run })
}

fn parse_evolve_args(args: &[String]) -> Result<CliCommand, String> {
    let mut digest_only = false;
    let mut since_ms = None;
    let mut base_branch = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--digest-only" => digest_only = true,
            "--since-ms" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--since-ms 缺少毫秒数值".to_owned())?;
                since_ms = Some(
                    val.parse::<i64>()
                        .map_err(|_| format!("无效的 --since-ms `{val}`"))?,
                );
            }
            "--base" => {
                i += 1;
                base_branch = Some(
                    args.get(i)
                        .ok_or_else(|| "--base 缺少分支名".to_owned())?
                        .clone(),
                );
            }
            other => return Err(format!("无法识别的 evolve 参数 `{other}`")),
        }
        i += 1;
    }
    Ok(CliCommand::Evolve {
        digest_only,
        since_ms,
        base_branch,
    })
}

fn parse_schedule_args(args: &[String]) -> Result<CliCommand, String> {
    let Some(act_str) = args.first().map(String::as_str) else {
        return Err(
            "用法：cargo xtask schedule <install|uninstall|status> [--at HH:MM] [--dry-run]"
                .to_owned(),
        );
    };
    let action = match act_str {
        "install" => ScheduleAction::Install,
        "uninstall" => ScheduleAction::Uninstall,
        "status" => ScheduleAction::Status,
        other => {
            return Err(format!(
                "未知的 schedule 动作 `{other}`，支持 install / uninstall / status"
            ));
        }
    };
    let mut at = None;
    let mut dry_run = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => dry_run = true,
            "--at" => {
                i += 1;
                at = Some(
                    args.get(i)
                        .ok_or_else(|| "--at 缺少 HH:MM 参数".to_owned())?
                        .clone(),
                );
            }
            other => return Err(format!("无法识别的 schedule 参数 `{other}`")),
        }
        i += 1;
    }
    Ok(CliCommand::Schedule {
        action,
        at,
        dry_run,
    })
}

fn parse_status_args(args: &[String]) -> Result<CliCommand, String> {
    let mut run_id = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--run" => {
                i += 1;
                run_id = Some(
                    args.get(i)
                        .ok_or_else(|| "--run 缺少 run-id".to_owned())?
                        .clone(),
                );
            }
            other => return Err(format!("无法识别的 status 参数 `{other}`")),
        }
        i += 1;
    }
    Ok(CliCommand::Status { run_id })
}

fn parse_ledger_args(args: &[String]) -> Result<CliCommand, String> {
    let mut tag = None;
    let mut limit = 20usize;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--tag" => {
                i += 1;
                tag = Some(
                    args.get(i)
                        .ok_or_else(|| "--tag 缺少标签名".to_owned())?
                        .clone(),
                );
            }
            "--limit" => {
                i += 1;
                let raw = args.get(i).ok_or_else(|| "--limit 缺少数量".to_owned())?;
                limit = raw
                    .parse::<usize>()
                    .map_err(|_| format!("无效的 --limit `{raw}`"))?;
            }
            other => return Err(format!("无法识别的 ledger 参数 `{other}`")),
        }
        i += 1;
    }
    Ok(CliCommand::Ledger { tag, limit })
}

const USAGE: &str = "\
zach-agent Harness (`cargo xtask`)

用法:
  cargo xtask init                                            初始化 .harness/config.toml 并缓存活跃端点
  cargo xtask run <plan-id-or-path> [--dry-run]               并发调度执行 Plan（支持 exclusive 重构屏障）
  cargo xtask evolve [--digest-only] [--since-ms <ms>]        立即触发增量轨迹取证与 Harness 自我进化
  cargo xtask daemon                                          零轮询常驻时钟（默认每日 01:00 自动触发 evolve）
  cargo xtask schedule <install|uninstall|status> [--at HH:MM] [--dry-run]
                                                              管理系统级每日定时进化任务
  cargo xtask status [--run <run-id>]                         查看水位线、端点与最近运行快照
  cargo xtask ledger [--tag <pattern_tag>] [--limit <n>]      查看代码根因账本与进化实验记录
";

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn parses_all_cli_subcommands() {
        assert_eq!(parse_cli_args(&s(&[])).unwrap(), CliCommand::Help);
        assert_eq!(parse_cli_args(&s(&["init"])).unwrap(), CliCommand::Init);
        assert_eq!(
            parse_cli_args(&s(&["run", "feat-01", "--dry-run"])).unwrap(),
            CliCommand::Run {
                plan: "feat-01".to_owned(),
                dry_run: true
            }
        );
        assert_eq!(
            parse_cli_args(&s(&["evolve", "--digest-only", "--since-ms", "100"])).unwrap(),
            CliCommand::Evolve {
                digest_only: true,
                since_ms: Some(100),
                base_branch: None
            }
        );
        assert_eq!(
            parse_cli_args(&s(&["schedule", "install", "--at", "01:00", "--dry-run"])).unwrap(),
            CliCommand::Schedule {
                action: ScheduleAction::Install,
                at: Some("01:00".to_owned()),
                dry_run: true
            }
        );
        assert_eq!(
            parse_cli_args(&s(&["ledger", "--tag", "defensive-glue", "--limit", "5"])).unwrap(),
            CliCommand::Ledger {
                tag: Some("defensive-glue".to_owned()),
                limit: 5
            }
        );
    }
}
