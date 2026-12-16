//! Plan TOML 拓扑解析（含 `exclusive` 重构屏障与 `touch_hints` 软排序）及 `.harness` 轻量状态与账本读写。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// `.harness` 目录树标准路径集合。
#[derive(Debug, Clone)]
pub struct HarnessPaths {
    pub repo_root: PathBuf,
}

impl HarnessPaths {
    #[must_use]
    pub fn new(repo_root: impl Into<PathBuf>) -> Self {
        Self {
            repo_root: repo_root.into(),
        }
    }

    #[must_use]
    pub fn harness_dir(&self) -> PathBuf {
        self.repo_root.join(".harness")
    }

    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.harness_dir().join("config.toml")
    }

    #[must_use]
    pub fn meta_file(&self) -> PathBuf {
        self.harness_dir().join("meta.json")
    }

    #[must_use]
    pub fn ledger_file(&self) -> PathBuf {
        self.harness_dir().join("ledger.jsonl")
    }

    #[must_use]
    pub fn evolution_log_file(&self) -> PathBuf {
        self.harness_dir().join("evolution_log.jsonl")
    }

    #[must_use]
    pub fn decisions_file(&self) -> PathBuf {
        self.harness_dir().join("decisions.md")
    }

    #[must_use]
    pub fn plans_dir(&self) -> PathBuf {
        self.harness_dir().join("plans")
    }

    #[must_use]
    pub fn runs_dir(&self) -> PathBuf {
        self.harness_dir().join("runs")
    }

    #[must_use]
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs_dir().join(run_id)
    }

    #[must_use]
    pub fn cache_targets_dir(&self) -> PathBuf {
        self.harness_dir().join("cache").join("cargo-targets")
    }

    #[must_use]
    pub fn worktrees_dir(&self) -> PathBuf {
        self.harness_dir().join("worktrees")
    }

    #[must_use]
    pub fn runtime_dir(&self) -> PathBuf {
        self.harness_dir().join("runtime")
    }

    #[must_use]
    pub fn agy_endpoint_file(&self) -> PathBuf {
        self.runtime_dir().join("agy_endpoint.json")
    }

    #[must_use]
    pub fn evolve_lock_file(&self) -> PathBuf {
        self.runtime_dir().join("evolve.lock")
    }

    /// 将用户输入解析为 Plan 文件路径：支持直接文件路径，或按 `<plan-id>` 定位 `.harness/plans/<id>.toml`。
    #[must_use]
    pub fn resolve_plan_path(&self, raw: &str) -> PathBuf {
        let candidate = Path::new(raw);
        if candidate.is_file() {
            return candidate.to_path_buf();
        }
        let repo_rel = self.repo_root.join(candidate);
        if repo_rel.is_file() {
            return repo_rel;
        }
        let stem = raw.strip_suffix(".toml").unwrap_or(raw);
        self.plans_dir().join(format!("{stem}.toml"))
    }
}

/// 极薄驱动类型选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DriverKind {
    #[default]
    Antigravity,
    Cli,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntigravityConfig {
    #[serde(default = "default_agy_model")]
    pub model: Option<String>,
    #[serde(default)]
    pub evolve_model: Option<String>,
}

fn default_agy_model() -> Option<String> {
    Some("pro".to_owned())
}

impl Default for AntigravityConfig {
    fn default() -> Self {
        Self {
            model: default_agy_model(),
            evolve_model: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CliDriverConfig {
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub trace_dir: Option<String>,
}

/// `.harness/config.toml` 配置模型。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessConfig {
    #[serde(default)]
    pub driver: DriverKind,
    #[serde(default = "default_llm_slots")]
    pub llm_slots: usize,
    #[serde(default = "default_rust_build_slots")]
    pub rust_build_slots: usize,
    #[serde(default = "default_frontend_slots")]
    pub frontend_slots: usize,
    #[serde(default = "default_max_rounds")]
    pub max_review_rounds: u32,
    #[serde(default = "default_max_rounds")]
    pub max_ci_fix_rounds: u32,
    #[serde(default = "default_evolve_daily_at")]
    pub evolve_daily_at: String,
    #[serde(default = "default_poll_interval_ms")]
    pub poll_interval_ms: u64,
    #[serde(default = "default_operation_timeout_secs")]
    pub operation_timeout_secs: u64,
    #[serde(default)]
    pub antigravity: AntigravityConfig,
    #[serde(default)]
    pub cli: CliDriverConfig,
}

const fn default_llm_slots() -> usize {
    3
}
const fn default_rust_build_slots() -> usize {
    2
}
const fn default_frontend_slots() -> usize {
    1
}
const fn default_max_rounds() -> u32 {
    2
}
fn default_evolve_daily_at() -> String {
    "01:00".to_owned()
}
const fn default_poll_interval_ms() -> u64 {
    3_000
}
const fn default_operation_timeout_secs() -> u64 {
    3_600
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            driver: DriverKind::Antigravity,
            llm_slots: default_llm_slots(),
            rust_build_slots: default_rust_build_slots(),
            frontend_slots: default_frontend_slots(),
            max_review_rounds: default_max_rounds(),
            max_ci_fix_rounds: default_max_rounds(),
            evolve_daily_at: default_evolve_daily_at(),
            poll_interval_ms: default_poll_interval_ms(),
            operation_timeout_secs: default_operation_timeout_secs(),
            antigravity: AntigravityConfig::default(),
            cli: CliDriverConfig::default(),
        }
    }
}

impl HarnessConfig {
    pub fn load_or_default(paths: &HarnessPaths) -> Result<Self, String> {
        let path = paths.config_file();
        if !path.is_file() {
            return Ok(Self::default());
        }
        let text =
            fs::read_to_string(&path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
        let cfg: Self =
            toml::from_str(&text).map_err(|e| format!("解析 {} 失败：{e}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.llm_slots == 0 || self.rust_build_slots == 0 || self.frontend_slots == 0 {
            return Err(
                "并发槽位数 llm_slots / rust_build_slots / frontend_slots 均必须 >= 1".to_owned(),
            );
        }
        parse_hh_mm(&self.evolve_daily_at)?;
        if self.driver == DriverKind::Cli && self.cli.program.trim().is_empty() {
            return Err("driver = \"cli\" 时必须配置 [cli].program".to_owned());
        }
        Ok(())
    }
}

/// 解析 `HH:MM`（24 小时制）为 `(hour, minute)`。
pub fn parse_hh_mm(raw: &str) -> Result<(u32, u32), String> {
    let trimmed = raw.trim();
    let Some((h_str, m_str)) = trimmed.split_once(':') else {
        return Err(format!("无效的时间格式 `{raw}`，应为 HH:MM（如 01:00）"));
    };
    let hour: u32 = h_str
        .parse()
        .map_err(|_| format!("无效的小时 `{h_str}`，应为 00-23"))?;
    let minute: u32 = m_str
        .parse()
        .map_err(|_| format!("无效的分钟 `{m_str}`，应为 00-59"))?;
    if hour > 23 || minute > 59 {
        return Err(format!("时间超出范围 `{raw}`，应为 00:00..=23:59"));
    }
    Ok((hour, minute))
}

fn default_base_branch() -> String {
    "main".to_owned()
}

/// `.harness/plans/<plan-id>.toml` 顶层定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanSpec {
    pub id: String,
    pub title: String,
    #[serde(default = "default_base_branch")]
    pub base_branch: String,
    pub tasks: Vec<TaskSpec>,
}

/// 单个任务定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSpec {
    pub id: String,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// 大规模跨 crate 零兼容重构屏障：待前置波次全部合入后独占全仓执行，完成后再扇出后续任务。
    #[serde(default)]
    pub exclusive: bool,
    /// 预估触碰的路径前缀提示（仅作降低并行合并冲突的软排序提示，不阻塞空闲槽位）。
    #[serde(default)]
    pub touch_hints: Vec<String>,
}

/// 经过拓扑校验并织入 `exclusive` 屏障依赖后的可执行 Plan。
#[derive(Debug, Clone)]
pub struct CompiledPlan {
    pub spec: PlanSpec,
    /// 按声明顺序决胜的确定性拓扑序。
    pub topo_order: Vec<String>,
    /// 织入 `exclusive` 前后波次屏障后的有效前置依赖表：`task_id -> 必须先完成的依赖集合`。
    pub effective_deps: BTreeMap<String, BTreeSet<String>>,
    /// 任务查找表。
    pub tasks_by_id: BTreeMap<String, TaskSpec>,
}

pub fn validate_safe_id(kind: &str, id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err(format!("{kind} ID 不能为空"));
    }
    if id.contains("..")
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!(
            "{kind} ID `{id}` 含非法字符，仅允许 ASCII 字母、数字、`-`、`_`、`.` 且禁止 `..`"
        ));
    }
    Ok(())
}

impl PlanSpec {
    pub fn from_toml_str(raw: &str) -> Result<CompiledPlan, String> {
        let spec: Self = toml::from_str(raw).map_err(|e| format!("解析 Plan TOML 失败：{e}"))?;
        spec.compile()
    }

    pub fn from_file(path: &Path) -> Result<CompiledPlan, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("读取 Plan 文件 {} 失败：{e}", path.display()))?;
        Self::from_toml_str(&raw)
    }

    pub fn compile(self) -> Result<CompiledPlan, String> {
        validate_safe_id("Plan", &self.id)?;
        if self.base_branch.trim().is_empty() {
            return Err("Plan base_branch 不能为空".to_owned());
        }
        if self.tasks.is_empty() {
            return Err(format!("Plan `{}` 至少需要包含 1 个 task", self.id));
        }

        let mut decl_index = BTreeMap::new();
        let mut tasks_by_id = BTreeMap::new();
        for (idx, task) in self.tasks.iter().enumerate() {
            validate_safe_id("Task", &task.id)?;
            if task.prompt.trim().is_empty() {
                return Err(format!("Task `{}` 的 prompt 不能为空", task.id));
            }
            if decl_index.insert(task.id.clone(), idx).is_some() {
                return Err(format!("Plan 中存在重复的 Task ID `{}`", task.id));
            }
            tasks_by_id.insert(task.id.clone(), task.clone());
        }

        let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
        let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut explicit_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for task in &self.tasks {
            in_degree.entry(task.id.clone()).or_insert(0);
            let entry = explicit_deps.entry(task.id.clone()).or_default();
            for dep in &task.depends_on {
                if dep == &task.id {
                    return Err(format!("Task `{}` 不能依赖自身", task.id));
                }
                if !tasks_by_id.contains_key(dep) {
                    return Err(format!("Task `{}` 依赖了不存在的 Task `{dep}`", task.id));
                }
                if entry.insert(dep.clone()) {
                    *in_degree.entry(task.id.clone()).or_insert(0) += 1;
                    dependents
                        .entry(dep.clone())
                        .or_default()
                        .push(task.id.clone());
                }
            }
        }

        let topo_order =
            topological_sort_deterministic(&self.tasks, &decl_index, &mut in_degree, &dependents)?;
        let effective_deps = weave_exclusive_barriers(&topo_order, &tasks_by_id, explicit_deps);

        Ok(CompiledPlan {
            spec: self,
            topo_order,
            effective_deps,
            tasks_by_id,
        })
    }
}

fn topological_sort_deterministic(
    tasks: &[TaskSpec],
    decl_index: &BTreeMap<String, usize>,
    in_degree: &mut BTreeMap<String, usize>,
    dependents: &BTreeMap<String, Vec<String>>,
) -> Result<Vec<String>, String> {
    let mut ready: Vec<String> = tasks
        .iter()
        .filter(|t| in_degree.get(&t.id).copied().unwrap_or(0) == 0)
        .map(|t| t.id.clone())
        .collect();
    let mut order = Vec::with_capacity(tasks.len());

    while !ready.is_empty() {
        ready.sort_by_key(|id| decl_index.get(id).copied().unwrap_or(usize::MAX));
        let current = ready.remove(0);
        if let Some(children) = dependents.get(&current) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        ready.push(child.clone());
                    }
                }
            }
        }
        order.push(current);
    }

    if order.len() != tasks.len() {
        let remaining: Vec<String> = tasks
            .iter()
            .filter(|t| in_degree.get(&t.id).copied().unwrap_or(0) > 0)
            .map(|t| t.id.clone())
            .collect();
        return Err(format!(
            "Plan 存在循环依赖，涉及任务：{}",
            remaining.join(" -> ")
        ));
    }
    Ok(order)
}

fn weave_exclusive_barriers(
    topo_order: &[String],
    tasks_by_id: &BTreeMap<String, TaskSpec>,
    mut effective_deps: BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<String>> {
    for (idx, task_id) in topo_order.iter().enumerate() {
        let is_exclusive = tasks_by_id.get(task_id).is_some_and(|t| t.exclusive);
        if !is_exclusive {
            continue;
        }
        for earlier in &topo_order[..idx] {
            if let Some(deps) = effective_deps.get_mut(task_id) {
                deps.insert(earlier.clone());
            }
        }
        for later in &topo_order[idx + 1..] {
            if let Some(deps) = effective_deps.get_mut(later) {
                deps.insert(task_id.clone());
            }
        }
    }
    effective_deps
}

impl CompiledPlan {
    /// 计算拓扑波次分层（用于 `--dry-run` 展示与屏障核验）。
    #[must_use]
    pub fn waves(&self) -> Vec<Vec<String>> {
        let mut completed = BTreeSet::new();
        let mut remaining: VecDeque<String> = self.topo_order.iter().cloned().collect();
        let mut waves = Vec::new();

        while !remaining.is_empty() {
            let mut current_wave = Vec::new();
            let mut next_remaining = VecDeque::new();
            for id in remaining {
                let deps_met = self
                    .effective_deps
                    .get(&id)
                    .is_none_or(|deps| deps.iter().all(|d| completed.contains(d)));
                if deps_met {
                    current_wave.push(id);
                } else {
                    next_remaining.push_back(id);
                }
            }
            if current_wave.is_empty() {
                break;
            }
            for id in &current_wave {
                completed.insert(id.clone());
            }
            waves.push(current_wave);
            remaining = next_remaining;
        }
        waves
    }

    /// 对当前就绪任务按与在途活跃任务的 `touch_hints` 路径前缀冲突数升序软排序（冲突越少越优先，声明序决胜）。
    #[must_use]
    pub fn rank_ready_tasks(&self, ready_ids: &[String], active_ids: &[String]) -> Vec<String> {
        let active_hints: Vec<String> = active_ids
            .iter()
            .filter_map(|id| self.tasks_by_id.get(id))
            .flat_map(|t| t.touch_hints.iter().map(|h| normalize_hint_path(h)))
            .filter(|h| !h.is_empty())
            .collect();

        let pos_map: BTreeMap<&str, usize> = self
            .topo_order
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();

        let mut ranked = ready_ids.to_vec();
        ranked.sort_by_key(|id| {
            let overlap = self
                .tasks_by_id
                .get(id)
                .map(|task| {
                    task.touch_hints
                        .iter()
                        .map(|h| normalize_hint_path(h))
                        .filter(|h| !h.is_empty())
                        .filter(|h| active_hints.iter().any(|ah| paths_overlap(h, ah)))
                        .count()
                })
                .unwrap_or(0);
            let pos = pos_map.get(id.as_str()).copied().unwrap_or(usize::MAX);
            (overlap, pos)
        });
        ranked
    }
}

fn normalize_hint_path(raw: &str) -> String {
    raw.trim().replace('\\', "/").trim_matches('/').to_owned()
}

fn paths_overlap(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
}

// ---- 轻量运行态快照、水位线与账本结构 ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BaselineMetrics {
    pub avg_task_tokens: u64,
    pub cache_hit_rate: f64,
    pub avg_task_duration_ms: u64,
    pub avg_retries: f64,
}

/// `.harness/meta.json` 进化水位线与基准指标。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct HarnessMeta {
    #[serde(default)]
    pub last_evolve_at_ms: i64,
    #[serde(default)]
    pub last_evolve_commit: Option<String>,
    #[serde(default)]
    pub baseline_metrics: Option<BaselineMetrics>,
}

impl HarnessMeta {
    pub fn load_or_default(paths: &HarnessPaths) -> Result<Self, String> {
        let path = paths.meta_file();
        if !path.is_file() {
            return Ok(Self::default());
        }
        read_json(&path)
    }

    pub fn save(&self, paths: &HarnessPaths) -> Result<(), String> {
        write_json_atomic(&paths.meta_file(), self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOverallStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskMilestone {
    Pending,
    Researching,
    Implementing,
    Verifying,
    Merged,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Research,
    Implement,
    ImplementFolded,
    VerifyCi,
    FixCi,
    Review,
    Refine,
    ResolveConflict,
    Merge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRunRecord {
    pub task_id: String,
    pub milestone: TaskMilestone,
    pub exclusive: bool,
    pub folded_research: bool,
    pub ci_fix_rounds: u32,
    pub review_rounds: u32,
    pub session_ids: Vec<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub merged_commit: Option<String>,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationRecord {
    pub task_id: String,
    pub kind: OperationKind,
    pub session_id: Option<String>,
    pub slot_wait_ms: u64,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
    pub succeeded: bool,
    pub note: Option<String>,
}

/// `.harness/runs/<run-id>/state.json` 运行快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSnapshot {
    pub run_id: String,
    pub plan_id: String,
    pub base_branch: String,
    pub status: RunOverallStatus,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
    pub tasks: Vec<TaskRunRecord>,
    pub operations: Vec<OperationRecord>,
}

impl RunSnapshot {
    pub fn save(&self, paths: &HarnessPaths) -> Result<(), String> {
        let file = paths.run_dir(&self.run_id).join("state.json");
        write_json_atomic(&file, self)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        read_json(path)
    }
}

/// `.harness/ledger.jsonl` 代码问题与根因修复账本条目。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LedgerEntry {
    pub timestamp_ms: i64,
    pub run_id: String,
    pub task_id: String,
    pub pattern_tag: String,
    pub summary: String,
    pub root_cause_fix: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvolutionOutcome {
    Pending,
    Validated,
    Reverted,
    NoChange,
}

/// `.harness/evolution_log.jsonl` 进化实验记录条目。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvolutionEntry {
    pub timestamp_ms: i64,
    pub commit: Option<String>,
    pub evidence: String,
    pub hypothesis: String,
    pub changes: Vec<String>,
    pub target_metric: String,
    pub outcome: EvolutionOutcome,
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("读取 JSON {} 失败：{e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("解析 JSON {} 失败：{e}", path.display()))
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录 {} 失败：{e}", parent.display()))?;
    }
    let payload = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("序列化 {} 失败：{e}", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.json");
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
    fs::write(&tmp_path, payload)
        .map_err(|e| format!("写入临时文件 {} 失败：{e}", tmp_path.display()))?;
    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("原子替换 {} 失败：{e}", path.display())
    })
}

pub fn append_jsonl<T: Serialize>(path: &Path, entry: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录 {} 失败：{e}", parent.display()))?;
    }
    let mut line =
        serde_json::to_string(entry).map_err(|e| format!("序列化 JSONL 条目失败：{e}"))?;
    line.push('\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("打开 {} 失败：{e}", path.display()))?;
    file.write_all(line.as_bytes())
        .map_err(|e| format!("追加写入 {} 失败：{e}", path.display()))
}

pub fn read_jsonl<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>, String> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let file = fs::File::open(path).map_err(|e| format!("打开 {} 失败：{e}", path.display()))?;
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for (idx, line_res) in reader.lines().enumerate() {
        let line =
            line_res.map_err(|e| format!("读取 {} 第 {} 行失败：{e}", path.display(), idx + 1))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let item: T = serde_json::from_str(trimmed)
            .map_err(|e| format!("解析 {} 第 {} 行 JSONL 失败：{e}", path.display(), idx + 1))?;
        out.push(item);
    }
    Ok(out)
}

#[must_use]
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_dag_and_weaves_exclusive_refactor_barriers() {
        let toml = r#"
            id = "refactor-plan"
            title = "并行小步 + 独占大重构屏障"
            base_branch = "main"

            [[tasks]]
            id = "t1"
            title = "前置任务 1"
            prompt = "实现模块 A"
            touch_hints = ["crates/tool-fs"]

            [[tasks]]
            id = "t2"
            title = "前置任务 2"
            prompt = "实现模块 B"
            touch_hints = ["crates/agent-core/src"]

            [[tasks]]
            id = "t3-refactor"
            title = "全仓零兼容重构"
            prompt = "统一签名并同步全部调用方"
            exclusive = true

            [[tasks]]
            id = "t4"
            title = "后续扇出 1"
            prompt = "扩展能力 1"

            [[tasks]]
            id = "t5"
            title = "后续扇出 2"
            prompt = "扩展能力 2"
        "#;

        let compiled = PlanSpec::from_toml_str(toml).unwrap();
        assert_eq!(
            compiled.waves(),
            vec![
                vec!["t1".to_owned(), "t2".to_owned()],
                vec!["t3-refactor".to_owned()],
                vec!["t4".to_owned(), "t5".to_owned()],
            ]
        );
        assert!(compiled.effective_deps["t3-refactor"].contains("t1"));
        assert!(compiled.effective_deps["t3-refactor"].contains("t2"));
        assert!(compiled.effective_deps["t4"].contains("t3-refactor"));
        assert!(compiled.effective_deps["t5"].contains("t3-refactor"));
    }

    #[test]
    fn rejects_cycles_missing_deps_and_unsafe_ids() {
        let cycle = r#"
            id = "cycle"
            title = "环检测"
            [[tasks]]
            id = "a"
            title = "A"
            prompt = "do a"
            depends_on = ["b"]
            [[tasks]]
            id = "b"
            title = "B"
            prompt = "do b"
            depends_on = ["a"]
        "#;
        let err = PlanSpec::from_toml_str(cycle).unwrap_err();
        assert!(err.contains("循环依赖"), "unexpected err: {err}");

        let bad_id = r#"
            id = "../escape"
            title = "非法 ID"
            [[tasks]]
            id = "a"
            title = "A"
            prompt = "do a"
        "#;
        assert!(PlanSpec::from_toml_str(bad_id).is_err());
    }

    #[test]
    fn touch_hints_soft_ranks_disjoint_paths_first() {
        let toml = r#"
            id = "rank-demo"
            title = "软排序"
            [[tasks]]
            id = "active"
            title = "在途"
            prompt = "edit core"
            touch_hints = ["crates/agent-core"]
            [[tasks]]
            id = "overlap"
            title = "同目录重叠"
            prompt = "edit core sub"
            touch_hints = ["crates/agent-core/src/lib.rs"]
            [[tasks]]
            id = "disjoint"
            title = "无重叠目录"
            prompt = "edit fs"
            touch_hints = ["crates/tool-fs"]
        "#;
        let compiled = PlanSpec::from_toml_str(toml).unwrap();
        let ranked = compiled.rank_ready_tasks(
            &["overlap".to_owned(), "disjoint".to_owned()],
            &["active".to_owned()],
        );
        assert_eq!(ranked, vec!["disjoint".to_owned(), "overlap".to_owned()]);
    }

    #[test]
    fn atomic_json_and_jsonl_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HarnessPaths::new(tmp.path());

        let meta = HarnessMeta {
            last_evolve_at_ms: 1_700_000_000_000,
            last_evolve_commit: Some("abc1234".to_owned()),
            baseline_metrics: Some(BaselineMetrics {
                avg_task_tokens: 42_000,
                cache_hit_rate: 0.78,
                avg_task_duration_ms: 95_000,
                avg_retries: 0.25,
            }),
        };
        meta.save(&paths).unwrap();
        assert_eq!(HarnessMeta::load_or_default(&paths).unwrap(), meta);

        let entry = LedgerEntry {
            timestamp_ms: 123,
            run_id: "run-1".to_owned(),
            task_id: "t1".to_owned(),
            pattern_tag: "defensive-glue".to_owned(),
            summary: "避免保留旧签名兼容包装".to_owned(),
            root_cause_fix: "统一替换为新结构体并更新调用方".to_owned(),
            files: vec!["crates/xtask/src/plan.rs".to_owned()],
        };
        append_jsonl(&paths.ledger_file(), &entry).unwrap();
        let loaded: Vec<LedgerEntry> = read_jsonl(&paths.ledger_file()).unwrap();
        assert_eq!(loaded, vec![entry]);
    }
}
