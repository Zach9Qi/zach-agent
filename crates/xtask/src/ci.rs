//! 增量 CI 影响面分析（含 Workspace 内部反向依赖闭包）、资源池门禁执行与编译器/单测核心报错提纯。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::worktree::CompileSlotPool;

pub type CiFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 变更集映射出的增量 CI 影响面。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImpactScope {
    pub full_rust_workspace: bool,
    pub rust_packages: BTreeSet<String>,
    pub tauri_changed: bool,
    pub dto_changed: bool,
    pub frontend_changed: bool,
}

impl ImpactScope {
    #[must_use]
    pub fn has_rust_work(&self) -> bool {
        self.full_rust_workspace || !self.rust_packages.is_empty() || self.tauri_changed
    }

    #[must_use]
    pub fn has_frontend_work(&self) -> bool {
        self.dto_changed || self.frontend_changed
    }

    /// 根据变更文件列表与仓库 `crates/*/Cargo.toml` 反向依赖图计算最小完备验证集。
    #[must_use]
    pub fn analyze(repo_root: &Path, changed_files: &[String]) -> Self {
        let graph = WorkspaceCrateGraph::load(repo_root);
        let mut scope = Self::default();
        let mut seed_crates = BTreeSet::new();
        let mut any_manifest_touched = false;

        for raw in changed_files {
            let path = raw.trim().replace('\\', "/");
            if path.is_empty() || path.starts_with(".harness/") {
                continue;
            }
            if matches!(
                path.as_str(),
                "Cargo.toml" | "Cargo.lock" | "clippy.toml" | "rustfmt.toml"
            ) || path.starts_with(".cargo/")
            {
                scope.full_rust_workspace = true;
                any_manifest_touched = true;
                continue;
            }
            if let Some(rest) = path.strip_prefix("crates/")
                && let Some((dir_name, sub)) = rest.split_once('/')
            {
                let pkg = graph
                    .dir_to_pkg
                    .get(dir_name)
                    .cloned()
                    .unwrap_or_else(|| dir_name.to_owned());
                seed_crates.insert(pkg.clone());
                if sub == "Cargo.toml" {
                    any_manifest_touched = true;
                }
                if dir_name == "runtime-dto" {
                    scope.dto_changed = true;
                }
            }
            if path.starts_with("src-tauri/") {
                scope.tauri_changed = true;
                if path == "src-tauri/Cargo.toml" {
                    any_manifest_touched = true;
                }
            }
            if path.starts_with("scripts/sync-ipc-types") || path.starts_with("src/types/ipc-") {
                scope.dto_changed = true;
            }
            if is_frontend_path(&path) {
                scope.frontend_changed = true;
            }
        }

        if any_manifest_touched && graph.all_headless_pkgs.contains("agent-core") {
            // crates/agent-core/tests/manifest.rs 负责全 workspace 成员 `[lints] workspace = true` 机械守卫。
            seed_crates.insert("agent-core".to_owned());
        }

        if !scope.full_rust_workspace {
            scope.rust_packages = graph.reverse_closure(&seed_crates);
        }
        scope
    }
}

fn is_frontend_path(path: &str) -> bool {
    path.starts_with("src/")
        || path.starts_with("scripts/")
        || path.starts_with("e2e/")
        || path.starts_with("e2e-tauri/")
        || matches!(
            path,
            "package.json"
                | "bun.lock"
                | "index.html"
                | "vite.config.ts"
                | "eslint.config.js"
                | "playwright.config.ts"
                | "vitest.tauri-e2e.config.ts"
                | "tsconfig.json"
                | "tsconfig.node.json"
                | "tsconfig.e2e.json"
                | "tsconfig.tauri-e2e.json"
        )
}

#[derive(Debug, Default)]
struct WorkspaceCrateGraph {
    dir_to_pkg: BTreeMap<String, String>,
    all_headless_pkgs: BTreeSet<String>,
    reverse_deps: BTreeMap<String, BTreeSet<String>>,
}

impl WorkspaceCrateGraph {
    fn load(repo_root: &Path) -> Self {
        let mut graph = Self::default();
        let crates_dir = repo_root.join("crates");
        let Ok(entries) = fs::read_dir(&crates_dir) else {
            return graph;
        };
        let mut manifests = Vec::new();
        for entry in entries.flatten() {
            let dir = entry.path();
            let manifest_path = dir.join("Cargo.toml");
            if !manifest_path.is_file() {
                continue;
            }
            let Some(dir_name) = dir.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(text) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            let Ok(table) = text.parse::<toml::Table>() else {
                continue;
            };
            let pkg_name = table
                .get("package")
                .and_then(toml::Value::as_table)
                .and_then(|p| p.get("name"))
                .and_then(toml::Value::as_str)
                .unwrap_or(dir_name)
                .to_owned();
            graph
                .dir_to_pkg
                .insert(dir_name.to_owned(), pkg_name.clone());
            graph.all_headless_pkgs.insert(pkg_name.clone());
            manifests.push((pkg_name, table));
        }

        for (pkg_name, table) in manifests {
            for section in ["dependencies", "dev-dependencies"] {
                let Some(deps) = table.get(section).and_then(toml::Value::as_table) else {
                    continue;
                };
                for (key, val) in deps {
                    let dep_pkg = val
                        .get("package")
                        .and_then(toml::Value::as_str)
                        .unwrap_or(key.as_str());
                    if dep_pkg != pkg_name && graph.all_headless_pkgs.contains(dep_pkg) {
                        graph
                            .reverse_deps
                            .entry(dep_pkg.to_owned())
                            .or_default()
                            .insert(pkg_name.clone());
                    }
                }
            }
        }
        graph
    }

    fn reverse_closure(&self, seeds: &BTreeSet<String>) -> BTreeSet<String> {
        let mut visited = seeds.clone();
        let mut queue: VecDeque<String> = seeds.iter().cloned().collect();
        while let Some(curr) = queue.pop_front() {
            if let Some(dependents) = self.reverse_deps.get(&curr) {
                for dep in dependents {
                    if visited.insert(dep.clone()) {
                        queue.push_back(dep.clone());
                    }
                }
            }
        }
        visited
    }
}

/// 单次增量 CI 执行结果。
#[derive(Debug, Clone)]
pub struct CiOutcome {
    pub passed: bool,
    pub slot_wait_ms: u64,
    pub raw_log: String,
    pub distilled_error: Option<String>,
}

/// 抽象增量 CI 执行器，便于默认跑真编译槽/前端槽，并在调度单测中注入确定性门禁。
pub trait CiRunner: Send + Sync + std::fmt::Debug {
    fn run_ci<'a>(
        &'a self,
        worktree_path: &'a Path,
        changed_files: &'a [String],
    ) -> CiFuture<'a, Result<CiOutcome, String>>;
}

/// 真实增量 CI 执行器：通过 `CompileSlotPool` 与 `frontend_slots` 正交限流。
#[derive(Debug, Clone)]
pub struct RealCiRunner {
    rust_slots: CompileSlotPool,
    frontend_slots: Arc<Semaphore>,
}

impl RealCiRunner {
    #[must_use]
    pub fn new(rust_slots: CompileSlotPool, frontend_slots: Arc<Semaphore>) -> Self {
        Self {
            rust_slots,
            frontend_slots,
        }
    }

    async fn run_rust_gates(
        &self,
        worktree_path: &Path,
        scope: &ImpactScope,
        raw_log: &mut String,
    ) -> Result<(bool, u64, Option<String>), String> {
        let (lease, wait_ms) = self.rust_slots.acquire().await?;
        let pkg_args = build_cargo_pkg_args(scope);

        let mut steps: Vec<(String, Vec<String>)> = vec![(
            "cargo fmt --check".to_owned(),
            vec![
                "fmt".to_owned(),
                "--all".to_owned(),
                "--".to_owned(),
                "--check".to_owned(),
            ],
        )];

        let mut clippy_args = vec!["clippy".to_owned()];
        clippy_args.extend(pkg_args.clone());
        clippy_args.extend(["--".to_owned(), "-D".to_owned(), "warnings".to_owned()]);
        steps.push(("cargo clippy".to_owned(), clippy_args));

        let mut test_args = vec!["test".to_owned()];
        test_args.extend(pkg_args);
        steps.push(("cargo test".to_owned(), test_args));

        for (label, args) in steps {
            let (ok, output) =
                exec_cmd(worktree_path, "cargo", &args, Some(&lease.target_dir)).await?;
            raw_log.push_str(&format!("=== {label} ===\n{output}\n"));
            if !ok {
                return Ok((false, wait_ms, Some(distill_ci_failure(&label, &output))));
            }
        }
        Ok((true, wait_ms, None))
    }

    async fn run_frontend_gates(
        &self,
        worktree_path: &Path,
        scope: &ImpactScope,
        raw_log: &mut String,
    ) -> Result<(bool, u64, Option<String>), String> {
        let start = Instant::now();
        let _permit = self
            .frontend_slots
            .acquire()
            .await
            .map_err(|e| format!("前端门禁信号量已关闭：{e}"))?;
        let wait_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);

        let mut scripts = Vec::new();
        if scope.dto_changed {
            scripts.push("ipc:check");
        }
        if scope.frontend_changed {
            scripts.extend(["typecheck", "lint", "test"]);
        }

        let bun_bin = if cfg!(windows) { "bun.exe" } else { "bun" };
        for script in scripts {
            let label = format!("bun run {script}");
            let args = vec!["run".to_owned(), script.to_owned()];
            let (ok, output) = exec_cmd(worktree_path, bun_bin, &args, None).await?;
            raw_log.push_str(&format!("=== {label} ===\n{output}\n"));
            if !ok {
                return Ok((false, wait_ms, Some(distill_ci_failure(&label, &output))));
            }
        }
        Ok((true, wait_ms, None))
    }
}

fn build_cargo_pkg_args(scope: &ImpactScope) -> Vec<String> {
    if scope.full_rust_workspace {
        if scope.tauri_changed {
            return vec!["--workspace".to_owned()];
        }
        return vec![
            "--workspace".to_owned(),
            "--exclude".to_owned(),
            "zach-agent".to_owned(),
        ];
    }
    let mut args = Vec::new();
    for pkg in &scope.rust_packages {
        args.push("-p".to_owned());
        args.push(pkg.clone());
    }
    if scope.tauri_changed {
        args.push("-p".to_owned());
        args.push("zach-agent".to_owned());
    }
    args
}

async fn exec_cmd(
    cwd: &Path,
    program: &str,
    args: &[String],
    cargo_target_dir: Option<&Path>,
) -> Result<(bool, String), String> {
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(cwd);
    if let Some(target_dir) = cargo_target_dir {
        cmd.env("CARGO_TARGET_DIR", target_dir);
    }
    let out = cmd
        .output()
        .await
        .map_err(|e| format!("执行 `{program} {}` 失败：{e}", args.join(" ")))?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((out.status.success(), combined))
}

impl CiRunner for RealCiRunner {
    fn run_ci<'a>(
        &'a self,
        worktree_path: &'a Path,
        changed_files: &'a [String],
    ) -> CiFuture<'a, Result<CiOutcome, String>> {
        Box::pin(async move {
            let scope = ImpactScope::analyze(worktree_path, changed_files);
            let mut raw_log = String::new();
            let mut total_wait_ms = 0u64;

            if scope.has_rust_work() {
                let (passed, wait_ms, err) = self
                    .run_rust_gates(worktree_path, &scope, &mut raw_log)
                    .await?;
                total_wait_ms = total_wait_ms.saturating_add(wait_ms);
                if !passed {
                    return Ok(CiOutcome {
                        passed: false,
                        slot_wait_ms: total_wait_ms,
                        raw_log,
                        distilled_error: err,
                    });
                }
            }

            if scope.has_frontend_work() {
                let (passed, wait_ms, err) = self
                    .run_frontend_gates(worktree_path, &scope, &mut raw_log)
                    .await?;
                total_wait_ms = total_wait_ms.saturating_add(wait_ms);
                if !passed {
                    return Ok(CiOutcome {
                        passed: false,
                        slot_wait_ms: total_wait_ms,
                        raw_log,
                        distilled_error: err,
                    });
                }
            }

            Ok(CiOutcome {
                passed: true,
                slot_wait_ms: total_wait_ms,
                raw_log,
                distilled_error: None,
            })
        })
    }
}

/// 剥离 `Compiling...` / `test ... ok` 等海量噪音，只保留核心编译/单测/Lint 报错块喂给修复会话。
#[must_use]
pub fn distill_ci_failure(step_label: &str, raw_output: &str) -> String {
    const MAX_LINES: usize = 120;
    const MAX_CHARS: usize = 8_000;

    let mut kept = Vec::new();
    for line in raw_output.lines() {
        let trimmed = line.trim_start();
        let is_cargo_progress = [
            "Compiling ",
            "Checking ",
            "Downloading ",
            "Downloaded ",
            "Locking ",
            "Blocking waiting for file lock",
            "Finished `",
            "Running unittests ",
            "Running tests/",
            "Doc-tests ",
        ]
        .iter()
        .any(|prefix| trimmed.starts_with(prefix));

        let is_passing_test = trimmed.starts_with("test ") && trimmed.ends_with(" ... ok");
        if is_cargo_progress || is_passing_test {
            continue;
        }
        kept.push(line);
    }

    while kept.first().is_some_and(|l| l.trim().is_empty()) {
        kept.remove(0);
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }

    let total = kept.len();
    let body = if total > MAX_LINES {
        let head = &kept[..70];
        let tail = &kept[total - 45..];
        format!(
            "{}\n... [已折叠中间 {} 行低熵输出，完整日志见 op 目录 ci.log] ...\n{}",
            head.join("\n"),
            total - 115,
            tail.join("\n")
        )
    } else {
        kept.join("\n")
    };

    let mut out = format!("[{step_label} 失败核心摘要]\n{body}");
    if out.len() > MAX_CHARS {
        let mut cut = MAX_CHARS;
        while !out.is_char_boundary(cut) {
            cut = cut.saturating_sub(1);
        }
        out.truncate(cut);
        out.push_str("\n... [已截断超长尾部，完整日志见 ci.log]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyzes_reverse_crate_closure_and_manifest_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let core_dir = tmp.path().join("crates").join("agent-core");
        let fs_dir = tmp.path().join("crates").join("tool-fs");
        let xtask_dir = tmp.path().join("crates").join("xtask");
        fs::create_dir_all(&core_dir).unwrap();
        fs::create_dir_all(&fs_dir).unwrap();
        fs::create_dir_all(&xtask_dir).unwrap();

        fs::write(
            core_dir.join("Cargo.toml"),
            "[package]\nname = \"agent-core\"\n",
        )
        .unwrap();
        fs::write(
            fs_dir.join("Cargo.toml"),
            "[package]\nname = \"tool-fs\"\n[dependencies]\nagent-core = { path = \"../agent-core\" }\n",
        )
        .unwrap();
        fs::write(
            xtask_dir.join("Cargo.toml"),
            "[package]\nname = \"xtask\"\n",
        )
        .unwrap();

        // 仅改 xtask 源码时，不连坐无关 crate
        let xtask_only = ImpactScope::analyze(tmp.path(), &["crates/xtask/src/plan.rs".to_owned()]);
        assert_eq!(
            xtask_only.rust_packages,
            BTreeSet::from(["xtask".to_owned()])
        );
        assert!(!xtask_only.has_frontend_work());

        // 改 agent-core 时自动带上反向依赖它的 tool-fs
        let core_edit =
            ImpactScope::analyze(tmp.path(), &["crates/agent-core/src/lib.rs".to_owned()]);
        assert_eq!(
            core_edit.rust_packages,
            BTreeSet::from(["agent-core".to_owned(), "tool-fs".to_owned()])
        );

        // 改任意子 crate 的 Cargo.toml 时自动附带 agent-core（跑 manifest lints 守卫）
        let manifest_edit =
            ImpactScope::analyze(tmp.path(), &["crates/xtask/Cargo.toml".to_owned()]);
        assert!(manifest_edit.rust_packages.contains("xtask"));
        assert!(manifest_edit.rust_packages.contains("agent-core"));
    }

    #[test]
    fn distills_noisy_cargo_logs_down_to_actual_errors() {
        let noisy = "\
   Compiling serde v1.0.229
   Checking agent-core v0.1.0
running 3 tests
test plan::tests::ok_1 ... ok
test plan::tests::ok_2 ... ok
test plan::tests::fail_case ... FAILED

failures:
---- plan::tests::fail_case stdout ----
thread 'plan::tests::fail_case' panicked at 'assertion failed'
";
        let summary = distill_ci_failure("cargo test", noisy);
        assert!(!summary.contains("Compiling serde"));
        assert!(!summary.contains("ok_1 ... ok"));
        assert!(summary.contains("fail_case ... FAILED"));
        assert!(summary.contains("assertion failed"));
    }
}
