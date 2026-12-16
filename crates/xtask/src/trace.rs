//! 本地会话轨迹（`transcript.jsonl` / CLI JSONL）毫秒级解析与 6 维定量异常锚点预聚合。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::plan::{BaselineMetrics, HarnessMeta, OperationKind, RunSnapshot};

/// 归一化后的单会话执行轨迹。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTrace {
    pub session_id: String,
    pub transcript_path: PathBuf,
    pub is_harness_session: bool,
    pub harness_role: Option<String>,
    pub assigned_worktree: Option<String>,
    pub expected_output_file: Option<String>,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub total_input_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub total_output_tokens: u64,
    pub steps: Vec<TraceStep>,
}

impl SessionTrace {
    #[must_use]
    pub fn total_tokens(&self) -> u64 {
        self.total_input_tokens
            .saturating_add(self.total_cache_read_tokens)
            .saturating_add(self.total_output_tokens)
    }

    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        match (self.started_at_ms, self.finished_at_ms) {
            (Some(s), Some(e)) if e > s => u64::try_from(e - s).unwrap_or(0),
            _ => 0,
        }
    }
}

/// 归一化单步轨迹记录（携带 `step_index` 供进化 Agent 下钻读取 `thinking` 原文）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceStep {
    pub step_index: u32,
    pub step_type: String,
    pub status: String,
    pub created_at_ms: Option<i64>,
    pub duration_ms: Option<u64>,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub exit_code: Option<i32>,
    pub content_bytes: usize,
    pub has_truncated_output: bool,
    pub content_preview: String,
    pub tool_calls: Vec<TraceToolCall>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceToolCall {
    pub name: String,
    pub target_path: Option<String>,
    pub command_line: Option<String>,
}

#[derive(Deserialize)]
struct RawTranscriptLine {
    #[serde(default)]
    step_index: u32,
    #[serde(rename = "type", default)]
    step_type: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_read_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    truncated_fields: Vec<String>,
    #[serde(default)]
    tool_calls: Vec<RawToolCall>,
}

#[derive(Deserialize)]
struct RawToolCall {
    #[serde(default)]
    name: String,
    #[serde(default)]
    args: serde_json::Value,
}

/// 在 `<appDataDir>/brain` 下发现自 `since_ms` 以来属于当前仓库项目的会话轨迹。
pub fn discover_local_transcripts(
    brain_dir: &Path,
    repo_root: &Path,
    known_ids: &BTreeSet<String>,
    since_ms: i64,
) -> Result<Vec<SessionTrace>, String> {
    if !brain_dir.is_dir() {
        return Ok(Vec::new());
    }
    let repo_norm = normalize_path_str(&repo_root.to_string_lossy());
    let repo_name = repo_root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let entries = fs::read_dir(brain_dir)
        .map_err(|e| format!("扫描 brain 目录 {} 失败：{e}", brain_dir.display()))?;
    let mut traces = Vec::new();

    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(conv_id) = dir.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let transcript = dir
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        if !transcript.is_file() {
            continue;
        }
        let mtime_ms = fs::metadata(&transcript)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .unwrap_or(0);
        if mtime_ms < since_ms {
            continue;
        }

        let is_known = known_ids.contains(conv_id);
        if !is_known && !transcript_mentions_repo(&transcript, &repo_norm, &repo_name) {
            continue;
        }

        if let Ok(trace) = parse_transcript_file(conv_id, &transcript, false)
            && trace.finished_at_ms.unwrap_or(mtime_ms) >= since_ms
            && !trace.steps.is_empty()
        {
            traces.push(trace);
        }
    }
    traces.sort_by_key(|t| t.started_at_ms.unwrap_or(0));
    Ok(traces)
}

fn transcript_mentions_repo(path: &Path, repo_norm: &str, repo_name: &str) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let reader = BufReader::new(file);
    for line in reader.lines().take(25).flatten() {
        let norm = line
            .replace("\\\\", "/")
            .replace('\\', "/")
            .to_ascii_lowercase();
        if (!repo_norm.is_empty() && norm.contains(repo_norm))
            || (!repo_name.is_empty() && norm.contains(&format!("/{repo_name}")))
        {
            return true;
        }
    }
    false
}

/// 解析单个 `transcript.jsonl` 为归一化 `SessionTrace`。
pub fn parse_transcript_file(
    session_id: &str,
    path: &Path,
    force_harness: bool,
) -> Result<SessionTrace, String> {
    let file =
        fs::File::open(path).map_err(|e| format!("打开轨迹文件 {} 失败：{e}", path.display()))?;
    let reader = BufReader::new(file);

    let mut steps = Vec::new();
    let mut total_in = 0u64;
    let mut total_cache = 0u64;
    let mut total_out = 0u64;
    let mut harness_role = None;
    let mut assigned_worktree = None;
    let mut expected_output_file = None;

    for line in reader.lines() {
        let Ok(raw_line) = line else {
            continue;
        };
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<RawTranscriptLine>(trimmed) else {
            continue;
        };

        if parsed.step_index == 0
            && let Some(content) = &parsed.content
        {
            harness_role = infer_harness_role(content);
            assigned_worktree = extract_backticked_after(content, "Worktree");
            expected_output_file = extract_output_json_path(content);
        }

        total_in = total_in.saturating_add(parsed.input_tokens);
        total_cache = total_cache.saturating_add(parsed.cache_read_tokens);
        total_out = total_out.saturating_add(parsed.output_tokens);

        let created_at_ms = parsed
            .created_at
            .as_deref()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.timestamp_millis());
        let content_ref = parsed.content.as_deref().unwrap_or("");
        let inline_dur = parse_inline_step_duration_ms(content_ref);

        let tool_calls = parsed
            .tool_calls
            .into_iter()
            .map(|tc| TraceToolCall {
                target_path: extract_arg_str(&tc.args, &["Path", "path", "TargetFile"]),
                command_line: extract_arg_str(&tc.args, &["CommandLine", "command"]),
                name: tc.name,
            })
            .collect();

        steps.push(TraceStep {
            step_index: parsed.step_index,
            step_type: parsed.step_type,
            status: parsed.status,
            created_at_ms,
            duration_ms: inline_dur,
            input_tokens: parsed.input_tokens,
            cache_read_tokens: parsed.cache_read_tokens,
            output_tokens: parsed.output_tokens,
            exit_code: parsed.exit_code,
            content_bytes: content_ref.len(),
            has_truncated_output: !parsed.truncated_fields.is_empty()
                || content_ref.contains("output was truncated"),
            content_preview: truncate_preview(content_ref, 240),
            tool_calls,
        });
    }

    // 用相邻步骤的时间戳补齐未内嵌 Created/Completed At 的步骤耗时。
    for idx in 0..steps.len() {
        if steps[idx].duration_ms.is_none()
            && let (Some(curr), Some(next)) = (
                steps[idx].created_at_ms,
                steps.get(idx + 1).and_then(|s| s.created_at_ms),
            )
            && next >= curr
        {
            steps[idx].duration_ms = u64::try_from(next - curr).ok();
        }
    }

    let started_at_ms = steps.iter().find_map(|s| s.created_at_ms);
    let finished_at_ms = steps.iter().rev().find_map(|s| s.created_at_ms);
    let is_harness = force_harness || harness_role.is_some();

    Ok(SessionTrace {
        session_id: session_id.to_owned(),
        transcript_path: path.to_path_buf(),
        is_harness_session: is_harness,
        harness_role,
        assigned_worktree,
        expected_output_file,
        started_at_ms,
        finished_at_ms,
        total_input_tokens: total_in,
        total_cache_read_tokens: total_cache,
        total_output_tokens: total_out,
        steps,
    })
}

fn infer_harness_role(prompt: &str) -> Option<String> {
    if prompt.contains("# 只读前置侦察任务：") {
        Some("research".to_owned())
    } else if prompt.contains("# 实现任务：") {
        Some("implement".to_owned())
    } else if prompt.contains("# 增量 CI 修复：") {
        Some("fix_ci".to_owned())
    } else if prompt.contains("# 净室静态代码审查") {
        Some("review".to_owned())
    } else if prompt.contains("# 审查意见自主收敛") {
        Some("refine".to_owned())
    } else if prompt.contains("# Harness 轨迹级自主进化") {
        Some("evolve".to_owned())
    } else {
        None
    }
}

fn extract_backticked_after(text: &str, marker: &str) -> Option<String> {
    for line in text.lines() {
        if line.contains(marker)
            && let Some((_, rest)) = line.split_once('`')
            && let Some((val, _)) = rest.split_once('`')
            && !val.is_empty()
        {
            return Some(val.to_owned());
        }
    }
    None
}

fn extract_output_json_path(text: &str) -> Option<String> {
    for part in text.split('`') {
        if part.ends_with("output.json") {
            return Some(part.to_owned());
        }
    }
    None
}

fn parse_inline_step_duration_ms(content: &str) -> Option<u64> {
    let mut created = None;
    let mut completed = None;
    for line in content.lines().take(4) {
        if let Some(ts) = line.strip_prefix("Created At: ") {
            created = chrono::DateTime::parse_from_rfc3339(ts.trim()).ok();
        } else if let Some(ts) = line.strip_prefix("Completed At: ") {
            completed = chrono::DateTime::parse_from_rfc3339(ts.trim()).ok();
        }
    }
    match (created, completed) {
        (Some(s), Some(e)) if e >= s => u64::try_from((e - s).num_milliseconds()).ok(),
        _ => None,
    }
}

/// 兼容 Antigravity `transcript.jsonl` 中双重 JSON 字符串编码（如 `"\"c:\\\\...\""`）与普通字符串参数。
fn extract_arg_str(args: &serde_json::Value, keys: &[&str]) -> Option<String> {
    let obj = args.as_object()?;
    for key in keys {
        let Some(val) = obj.get(*key) else {
            continue;
        };
        let Some(raw) = val.as_str() else {
            continue;
        };
        let unquoted = if raw.starts_with('"') && raw.ends_with('"') {
            serde_json::from_str::<String>(raw).unwrap_or_else(|_| raw.to_owned())
        } else {
            raw.to_owned()
        };
        if !unquoted.is_empty() {
            return Some(unquoted);
        }
    }
    None
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_owned()
    } else {
        let prefix: String = text.chars().take(max_chars).collect();
        format!("{prefix}...")
    }
}

fn normalize_path_str(raw: &str) -> String {
    raw.trim()
        .replace("\\\\", "/")
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

// ---- 6 维取证预聚合报告（输出为 evolve_digest.json） ----

const MAX_ANCHORS_PER_DIMENSION: usize = 25;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AnomalyTotals {
    pub guidance_violations: usize,
    pub retry_thrash: usize,
    pub flow_stalls: usize,
    pub intra_session_repeats: usize,
    pub cross_stage_repeats: usize,
    pub context_bloat: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvolveDigest {
    pub generated_at_ms: i64,
    pub since_ms: i64,
    pub session_count: usize,
    pub harness_run_count: usize,
    pub anomaly_totals: AnomalyTotals,
    pub evolution_comparison: EvolutionComparison,
    pub guidance_violations: Vec<GuidanceViolationAnchor>,
    pub retry_thrash: Vec<RetryThrashAnchor>,
    pub flow_stalls: Vec<FlowStallAnchor>,
    pub duplicate_context: DuplicateContextReport,
    pub context_bloat: Vec<ContextBloatAnchor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvolutionComparison {
    pub current_metrics: BaselineMetrics,
    pub previous_baseline: Option<BaselineMetrics>,
    pub token_delta_pct: Option<f64>,
    pub cache_hit_delta: Option<f64>,
    pub duration_delta_pct: Option<f64>,
    pub retry_delta: Option<f64>,
    pub verdict: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuidanceViolationAnchor {
    pub session_id: String,
    pub transcript_path: String,
    pub step_index: u32,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryThrashAnchor {
    pub session_id: String,
    pub transcript_path: String,
    pub start_step: u32,
    pub end_step: u32,
    pub kind: String,
    pub occurrences: usize,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowStallAnchor {
    pub source: String,
    pub transcript_path: Option<String>,
    pub step_index: Option<u32>,
    pub duration_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DuplicateContextReport {
    pub intra_session_repeats: Vec<IntraSessionRepeat>,
    pub cross_stage_repeats: Vec<CrossStageRepeat>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntraSessionRepeat {
    pub session_id: String,
    pub transcript_path: String,
    pub file_path: String,
    pub read_steps: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossStageRepeat {
    pub run_id: String,
    pub task_id: String,
    pub file_path: String,
    pub sessions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextBloatAnchor {
    pub session_id: String,
    pub transcript_path: String,
    pub step_index: u32,
    pub kind: String,
    pub tokens_or_bytes: u64,
    pub detail: String,
}

/// 执行 6 维轨迹预聚合，生成高信息密度且附带精确 `step_index` 锚点的体检报告。
#[must_use]
pub fn build_evolve_digest(
    meta: &HarnessMeta,
    traces: &[SessionTrace],
    recent_runs: &[RunSnapshot],
    now_ms: i64,
) -> EvolveDigest {
    let mut retry_thrash = Vec::new();
    let mut guidance_violations = Vec::new();
    let mut flow_stalls = Vec::new();
    let mut intra_repeats = Vec::new();
    let mut context_bloat = Vec::new();
    let mut per_session_reads: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for trace in traces {
        scan_session_guidance(trace, &mut guidance_violations);
        scan_session_retry_thrash(trace, &mut retry_thrash);
        scan_session_stalls_and_bloat(trace, &mut flow_stalls, &mut context_bloat);
        let reads = scan_session_duplicate_reads(trace, &mut intra_repeats);
        per_session_reads.insert(trace.session_id.clone(), reads);
    }

    let mut cross_stage_repeats = scan_cross_stage_duplicate_reads(recent_runs, &per_session_reads);
    scan_run_snapshots_for_stalls_and_ping_pong(recent_runs, &mut flow_stalls, &mut retry_thrash);

    let anomaly_totals = AnomalyTotals {
        guidance_violations: guidance_violations.len(),
        retry_thrash: retry_thrash.len(),
        flow_stalls: flow_stalls.len(),
        intra_session_repeats: intra_repeats.len(),
        cross_stage_repeats: cross_stage_repeats.len(),
        context_bloat: context_bloat.len(),
    };
    let comparison =
        compute_evolution_comparison(meta, traces, recent_runs, anomaly_totals.retry_thrash);

    // 按影响严重度降序保留 Top-N 高价值异常锚点，防止历史积压会话导致进化提示词膨胀浪费 Token。
    guidance_violations.truncate(MAX_ANCHORS_PER_DIMENSION);
    retry_thrash.sort_by_key(|b| std::cmp::Reverse(b.occurrences));
    retry_thrash.truncate(MAX_ANCHORS_PER_DIMENSION);
    flow_stalls.sort_by_key(|b| std::cmp::Reverse(b.duration_ms));
    flow_stalls.truncate(MAX_ANCHORS_PER_DIMENSION);
    intra_repeats.sort_by_key(|b| std::cmp::Reverse(b.read_steps.len()));
    intra_repeats.truncate(MAX_ANCHORS_PER_DIMENSION);
    cross_stage_repeats.sort_by_key(|b| std::cmp::Reverse(b.sessions.len()));
    cross_stage_repeats.truncate(MAX_ANCHORS_PER_DIMENSION);
    context_bloat.sort_by_key(|b| std::cmp::Reverse(b.tokens_or_bytes));
    context_bloat.truncate(MAX_ANCHORS_PER_DIMENSION);

    EvolveDigest {
        generated_at_ms: now_ms,
        since_ms: meta.last_evolve_at_ms,
        session_count: traces.len(),
        harness_run_count: recent_runs.len(),
        anomaly_totals,
        evolution_comparison: comparison,
        guidance_violations,
        retry_thrash,
        flow_stalls,
        duplicate_context: DuplicateContextReport {
            intra_session_repeats: intra_repeats,
            cross_stage_repeats,
        },
        context_bloat,
    }
}

fn compute_evolution_comparison(
    meta: &HarnessMeta,
    traces: &[SessionTrace],
    runs: &[RunSnapshot],
    thrash_chains: usize,
) -> EvolutionComparison {
    let denom = traces.len().max(1) as u64;
    let sum_in: u64 = traces.iter().map(|t| t.total_input_tokens).sum();
    let sum_cache: u64 = traces.iter().map(|t| t.total_cache_read_tokens).sum();
    let sum_total: u64 = traces.iter().map(SessionTrace::total_tokens).sum();
    let sum_dur: u64 = traces.iter().map(SessionTrace::duration_ms).sum();

    let cache_denom = sum_in.saturating_add(sum_cache);
    let cache_hit_rate = if cache_denom == 0 {
        0.0
    } else {
        (sum_cache as f64) / (cache_denom as f64)
    };

    let task_retries: u32 = runs
        .iter()
        .flat_map(|r| &r.tasks)
        .map(|t| t.ci_fix_rounds + t.review_rounds.saturating_sub(1))
        .sum();
    let total_retry_events = (task_retries as usize).saturating_add(thrash_chains);
    let avg_retries = (total_retry_events as f64) / (denom as f64);

    let current = BaselineMetrics {
        avg_task_tokens: sum_total / denom,
        cache_hit_rate,
        avg_task_duration_ms: sum_dur / denom,
        avg_retries,
    };

    let Some(prev) = meta.baseline_metrics.clone() else {
        return EvolutionComparison {
            current_metrics: current,
            previous_baseline: None,
            token_delta_pct: None,
            cache_hit_delta: None,
            duration_delta_pct: None,
            retry_delta: None,
            verdict: "no_prior_baseline".to_owned(),
        };
    };

    let token_delta = pct_delta(prev.avg_task_tokens, current.avg_task_tokens);
    let dur_delta = pct_delta(prev.avg_task_duration_ms, current.avg_task_duration_ms);
    let cache_delta = current.cache_hit_rate - prev.cache_hit_rate;
    let retry_delta = current.avg_retries - prev.avg_retries;

    let verdict = if token_delta <= -5.0 || dur_delta <= -10.0 || retry_delta <= -0.2 {
        "improved"
    } else if token_delta >= 10.0 || dur_delta >= 15.0 || retry_delta >= 0.3 {
        "regressed"
    } else {
        "neutral"
    };

    EvolutionComparison {
        current_metrics: current,
        previous_baseline: Some(prev),
        token_delta_pct: Some(token_delta),
        cache_hit_delta: Some(cache_delta),
        duration_delta_pct: Some(dur_delta),
        retry_delta: Some(retry_delta),
        verdict: verdict.to_owned(),
    }
}

fn pct_delta(prev: u64, curr: u64) -> f64 {
    if prev == 0 {
        0.0
    } else {
        ((curr as f64) - (prev as f64)) / (prev as f64) * 100.0
    }
}

fn scan_session_guidance(trace: &SessionTrace, out: &mut Vec<GuidanceViolationAnchor>) {
    let t_path = trace.transcript_path.to_string_lossy().into_owned();
    let is_readonly_role = matches!(trace.harness_role.as_deref(), Some("research" | "review"));
    let wt_norm = trace.assigned_worktree.as_deref().map(normalize_path_str);
    let exp_out_norm = trace
        .expected_output_file
        .as_deref()
        .map(normalize_path_str);
    let mut wrote_expected_output = false;

    for step in &trace.steps {
        for tc in &step.tool_calls {
            let is_write_tool = matches!(tc.name.as_str(), "edit_file" | "write_file");
            if is_write_tool && let Some(target) = &tc.target_path {
                let target_norm = normalize_path_str(target);
                if exp_out_norm.as_deref() == Some(target_norm.as_str())
                    || target_norm.ends_with("/output.json")
                {
                    wrote_expected_output = true;
                } else if is_readonly_role {
                    out.push(GuidanceViolationAnchor {
                        session_id: trace.session_id.clone(),
                        transcript_path: t_path.clone(),
                        step_index: step.step_index,
                        kind: "readonly_role_mutated_file".to_owned(),
                        detail: format!(
                            "只读 `{}` 会话调用 `{}` 修改了 `{target}`",
                            trace.harness_role.as_deref().unwrap_or("readonly"),
                            tc.name
                        ),
                    });
                } else if let Some(wt) = &wt_norm
                    && !target_norm.starts_with(wt)
                    && !target_norm.contains("/.harness/")
                    && !target_norm.contains("/.gemini/")
                {
                    out.push(GuidanceViolationAnchor {
                        session_id: trace.session_id.clone(),
                        transcript_path: t_path.clone(),
                        step_index: step.step_index,
                        kind: "edited_outside_assigned_worktree".to_owned(),
                        detail: format!("目标路径 `{target}` 不在分配的隔离 Worktree 内"),
                    });
                }
            }

            if trace.is_harness_session
                && tc.name == "run_command"
                && let Some(cmd) = &tc.command_line
                && cmd.contains("cargo test")
                && cmd.contains("--workspace")
            {
                out.push(GuidanceViolationAnchor {
                    session_id: trace.session_id.clone(),
                    transcript_path: t_path.clone(),
                    step_index: step.step_index,
                    kind: "redundant_full_workspace_test".to_owned(),
                    detail: format!("会话内手工执行了全量 `{cmd}`，与紧随其后的增量 CI 重复做功"),
                });
            }
        }
    }

    if trace.is_harness_session && trace.expected_output_file.is_some() && !wrote_expected_output {
        let last_step = trace.steps.last().map_or(0, |s| s.step_index);
        out.push(GuidanceViolationAnchor {
            session_id: trace.session_id.clone(),
            transcript_path: t_path,
            step_index: last_step,
            kind: "missing_output_json".to_owned(),
            detail: "Harness 会话结束前未按契约写入 output.json".to_owned(),
        });
    }
}

fn scan_session_retry_thrash(trace: &SessionTrace, out: &mut Vec<RetryThrashAnchor>) {
    let t_path = trace.transcript_path.to_string_lossy().into_owned();

    // 1. 连续非零退出码命令重试链（或 PowerShell && 语法踩坑）
    let mut fail_run: Vec<(u32, String)> = Vec::new();
    for step in &trace.steps {
        if let Some(code) = step.exit_code {
            if code != 0 {
                fail_run.push((step.step_index, step.content_preview.clone()));
            } else {
                flush_fail_chain(&trace.session_id, &t_path, &mut fail_run, out);
            }
        }
    }
    flush_fail_chain(&trace.session_id, &t_path, &mut fail_run, out);

    // 2. 同一文件连续 edit_file 失败或原地反复修改
    let mut last_edit_file: Option<String> = None;
    let mut edit_steps: Vec<u32> = Vec::new();
    for step in &trace.steps {
        for tc in &step.tool_calls {
            if tc.name == "edit_file"
                && let Some(path) = &tc.target_path
            {
                let norm = normalize_path_str(path);
                if last_edit_file.as_deref() == Some(norm.as_str()) {
                    edit_steps.push(step.step_index);
                } else {
                    if edit_steps.len() >= 3
                        && let Some(prev_file) = &last_edit_file
                    {
                        out.push(RetryThrashAnchor {
                            session_id: trace.session_id.clone(),
                            transcript_path: t_path.clone(),
                            start_step: edit_steps[0],
                            end_step: *edit_steps.last().unwrap_or(&edit_steps[0]),
                            kind: "repeated_edit_same_file".to_owned(),
                            occurrences: edit_steps.len(),
                            detail: format!(
                                "对 `{prev_file}` 连续执行了 {} 次 edit_file",
                                edit_steps.len()
                            ),
                        });
                    }
                    last_edit_file = Some(norm);
                    edit_steps.clear();
                    edit_steps.push(step.step_index);
                }
            }
        }
    }
    if edit_steps.len() >= 3
        && let Some(prev_file) = last_edit_file
    {
        out.push(RetryThrashAnchor {
            session_id: trace.session_id.clone(),
            transcript_path: t_path,
            start_step: edit_steps[0],
            end_step: *edit_steps.last().unwrap_or(&edit_steps[0]),
            kind: "repeated_edit_same_file".to_owned(),
            occurrences: edit_steps.len(),
            detail: format!(
                "对 `{prev_file}` 连续执行了 {} 次 edit_file",
                edit_steps.len()
            ),
        });
    }
}

fn flush_fail_chain(
    session_id: &str,
    t_path: &str,
    fail_run: &mut Vec<(u32, String)>,
    out: &mut Vec<RetryThrashAnchor>,
) {
    if fail_run.len() >= 2 {
        let start = fail_run[0].0;
        let end = fail_run.last().map_or(start, |(s, _)| *s);
        let sample = fail_run[0].1.lines().last().unwrap_or("").to_owned();
        out.push(RetryThrashAnchor {
            session_id: session_id.to_owned(),
            transcript_path: t_path.to_owned(),
            start_step: start,
            end_step: end,
            kind: "consecutive_command_failures".to_owned(),
            occurrences: fail_run.len(),
            detail: format!("连续 {} 次命令非零退出，首条摘要：{sample}", fail_run.len()),
        });
    }
    fail_run.clear();
}

fn scan_session_stalls_and_bloat(
    trace: &SessionTrace,
    stalls: &mut Vec<FlowStallAnchor>,
    bloat: &mut Vec<ContextBloatAnchor>,
) {
    let t_path = trace.transcript_path.to_string_lossy().into_owned();
    let mut prev_cache_tokens = 0u64;

    for step in &trace.steps {
        if let Some(dur) = step.duration_ms
            && dur >= 60_000
        {
            stalls.push(FlowStallAnchor {
                source: format!("session:{}", trace.session_id),
                transcript_path: Some(t_path.clone()),
                step_index: Some(step.step_index),
                duration_ms: dur,
                detail: format!("单步耗时高达 {dur}ms（type={}）", step.step_type),
            });
        }
        if step.status == "RUNNING" {
            stalls.push(FlowStallAnchor {
                source: format!("session:{}", trace.session_id),
                transcript_path: Some(t_path.clone()),
                step_index: Some(step.step_index),
                duration_ms: step.duration_ms.unwrap_or(0),
                detail: "命令超时转入后台异步等待（status=RUNNING）".to_owned(),
            });
        }

        for tc in &step.tool_calls {
            if tc.name == "read_file"
                && let Some(p) = &tc.target_path
            {
                let norm = normalize_path_str(p);
                let is_noisy = norm.ends_with("/cargo.lock")
                    || norm.ends_with("/bun.lock")
                    || norm.contains(".generated.")
                    || norm.contains("/target/")
                    || norm.contains("/dist/");
                if is_noisy {
                    bloat.push(ContextBloatAnchor {
                        session_id: trace.session_id.clone(),
                        transcript_path: t_path.clone(),
                        step_index: step.step_index,
                        kind: "read_lock_or_generated_file".to_owned(),
                        tokens_or_bytes: step.input_tokens,
                        detail: format!("直接读取了高噪音/生成产物文件 `{p}`"),
                    });
                }
            }
        }

        if step.has_truncated_output || step.content_bytes > 20_000 {
            bloat.push(ContextBloatAnchor {
                session_id: trace.session_id.clone(),
                transcript_path: t_path.clone(),
                step_index: step.step_index,
                kind: "huge_tool_output".to_owned(),
                tokens_or_bytes: u64::try_from(step.content_bytes).unwrap_or(u64::MAX),
                detail: format!("单步工具返回 {} 字节未裁剪输出", step.content_bytes),
            });
        }

        if step.step_index > 1 && step.input_tokens >= 25_000 {
            bloat.push(ContextBloatAnchor {
                session_id: trace.session_id.clone(),
                transcript_path: t_path.clone(),
                step_index: step.step_index,
                kind: "uncached_input_spike".to_owned(),
                tokens_or_bytes: step.input_tokens,
                detail: format!(
                    "单步新增未命中缓存的 input_tokens 高达 {}",
                    step.input_tokens
                ),
            });
        }
        if prev_cache_tokens >= 10_000
            && (step.input_tokens > 0 || step.cache_read_tokens > 0)
            && step.cache_read_tokens.saturating_mul(2) < prev_cache_tokens
        {
            bloat.push(ContextBloatAnchor {
                session_id: trace.session_id.clone(),
                transcript_path: t_path.clone(),
                step_index: step.step_index,
                kind: "prefix_cache_cliff".to_owned(),
                tokens_or_bytes: step.cache_read_tokens,
                detail: format!(
                    "前缀缓存命中骤降：上一步 cache_read={} -> 当前步 {}",
                    prev_cache_tokens, step.cache_read_tokens
                ),
            });
        }
        if step.cache_read_tokens > 0 || step.input_tokens > 0 {
            prev_cache_tokens = step.cache_read_tokens;
        }
    }
}

fn scan_session_duplicate_reads(
    trace: &SessionTrace,
    intra_out: &mut Vec<IntraSessionRepeat>,
) -> BTreeSet<String> {
    let t_path = trace.transcript_path.to_string_lossy().into_owned();
    let mut file_steps: BTreeMap<String, Vec<u32>> = BTreeMap::new();

    for step in &trace.steps {
        for tc in &step.tool_calls {
            if tc.name == "read_file"
                && let Some(p) = &tc.target_path
            {
                file_steps
                    .entry(normalize_path_str(p))
                    .or_default()
                    .push(step.step_index);
            }
        }
    }

    let mut unique_files = BTreeSet::new();
    for (file_path, steps) in file_steps {
        unique_files.insert(file_path.clone());
        if steps.len() >= 2 {
            intra_out.push(IntraSessionRepeat {
                session_id: trace.session_id.clone(),
                transcript_path: t_path.clone(),
                file_path,
                read_steps: steps,
            });
        }
    }
    unique_files
}

fn scan_cross_stage_duplicate_reads(
    runs: &[RunSnapshot],
    per_session_reads: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<CrossStageRepeat> {
    let mut out = Vec::new();
    for run in runs {
        for task in &run.tasks {
            if task.session_ids.len() < 2 {
                continue;
            }
            let mut file_to_sessions: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for sid in &task.session_ids {
                if let Some(files) = per_session_reads.get(sid) {
                    for f in files {
                        file_to_sessions
                            .entry(f.clone())
                            .or_default()
                            .push(sid.clone());
                    }
                }
            }
            for (file_path, sessions) in file_to_sessions {
                if sessions.len() >= 2 {
                    out.push(CrossStageRepeat {
                        run_id: run.run_id.clone(),
                        task_id: task.task_id.clone(),
                        file_path,
                        sessions,
                    });
                }
            }
        }
    }
    out
}

fn scan_run_snapshots_for_stalls_and_ping_pong(
    runs: &[RunSnapshot],
    stalls: &mut Vec<FlowStallAnchor>,
    thrash: &mut Vec<RetryThrashAnchor>,
) {
    for run in runs {
        for op in &run.operations {
            if op.slot_wait_ms >= 30_000 {
                stalls.push(FlowStallAnchor {
                    source: format!("run:{}:task:{}", run.run_id, op.task_id),
                    transcript_path: None,
                    step_index: None,
                    duration_ms: op.slot_wait_ms,
                    detail: format!("操作 `{:?}` 等待资源槽耗时 {}ms", op.kind, op.slot_wait_ms),
                });
            }
            let op_dur = u64::try_from((op.finished_at_ms - op.started_at_ms).max(0)).unwrap_or(0);
            if op.kind == OperationKind::VerifyCi && op_dur >= 180_000 {
                stalls.push(FlowStallAnchor {
                    source: format!("run:{}:task:{}", run.run_id, op.task_id),
                    transcript_path: None,
                    step_index: None,
                    duration_ms: op_dur,
                    detail: format!("增量 CI 执行耗时过长（{op_dur}ms），建议检查裁剪粒度"),
                });
            }
        }

        for task in &run.tasks {
            if task.ci_fix_rounds >= 2 || task.review_rounds >= 2 {
                thrash.push(RetryThrashAnchor {
                    session_id: task.session_ids.last().cloned().unwrap_or_default(),
                    transcript_path: String::new(),
                    start_step: 0,
                    end_step: 0,
                    kind: "multi_round_stage_ping_pong".to_owned(),
                    occurrences: (task.ci_fix_rounds + task.review_rounds) as usize,
                    detail: format!(
                        "Run `{}` Task `{}` 经历 ci_fix_rounds={} / review_rounds={}",
                        run.run_id, task.task_id, task.ci_fix_rounds, task.review_rounds
                    ),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_double_encoded_agy_transcript_and_extracts_6d_anomalies() {
        let tmp = tempfile::tempdir().unwrap();
        let transcript = tmp.path().join("transcript.jsonl");
        let lines = [
            serde_json::json!({
                "step_index": 0,
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-12-16T01:00:00Z",
                "content": "# 只读前置侦察任务：t1 — Demo\n请将摘要写入 `C:/repo/.harness/runs/r1/ops/t1/output.json`"
            }),
            serde_json::json!({
                "step_index": 1,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-16T01:00:02Z",
                "input_tokens": 12000,
                "cache_read_tokens": 15000,
                "output_tokens": 500,
                "tool_calls": [
                    { "name": "read_file", "args": { "Path": "\"C:\\\\repo\\\\Cargo.lock\"" } },
                    { "name": "read_file", "args": { "Path": "\"C:\\\\repo\\\\src\\\\a.rs\"" } },
                    { "name": "edit_file", "args": { "Path": "\"C:\\\\repo\\\\src\\\\a.rs\"" } }
                ]
            }),
            serde_json::json!({
                "step_index": 2,
                "type": "GENERIC",
                "status": "DONE",
                "exit_code": 1,
                "created_at": "2026-12-16T01:01:10Z",
                "content": "Created At: 2026-12-16T01:00:05Z\nCompleted At: 2026-12-16T01:01:10Z\nerror: && not supported"
            }),
            serde_json::json!({
                "step_index": 3,
                "type": "GENERIC",
                "status": "DONE",
                "exit_code": 1,
                "created_at": "2026-12-16T01:01:15Z",
                "content": "Command failed again"
            }),
            serde_json::json!({
                "step_index": 4,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-16T01:01:16Z",
                "input_tokens": 30000,
                "cache_read_tokens": 1000,
                "output_tokens": 200,
                "tool_calls": [
                    { "name": "read_file", "args": { "Path": "\"C:\\\\repo\\\\src\\\\a.rs\"" } }
                ]
            }),
        ];

        let raw = lines
            .iter()
            .map(|v| serde_json::to_string(v).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&transcript, raw).unwrap();

        let trace = parse_transcript_file("conv-1", &transcript, false).unwrap();
        assert!(trace.is_harness_session);
        assert_eq!(trace.harness_role.as_deref(), Some("research"));

        let meta = HarnessMeta {
            last_evolve_at_ms: 0,
            last_evolve_commit: None,
            baseline_metrics: Some(BaselineMetrics {
                avg_task_tokens: 30_000,
                cache_hit_rate: 0.6,
                avg_task_duration_ms: 40_000,
                avg_retries: 0.0,
            }),
        };
        let digest = build_evolve_digest(&meta, &[trace], &[], 1_800_000_000_000);

        assert_eq!(digest.evolution_comparison.verdict, "regressed");
        assert!(
            digest
                .guidance_violations
                .iter()
                .any(|v| v.kind == "readonly_role_mutated_file" && v.step_index == 1)
        );
        assert!(
            digest
                .guidance_violations
                .iter()
                .any(|v| v.kind == "missing_output_json")
        );
        assert!(
            digest
                .retry_thrash
                .iter()
                .any(|r| r.kind == "consecutive_command_failures"
                    && r.start_step == 2
                    && r.end_step == 3)
        );
        assert!(
            digest
                .flow_stalls
                .iter()
                .any(|s| s.step_index == Some(2) && s.duration_ms == 65_000)
        );
        assert_eq!(digest.duplicate_context.intra_session_repeats.len(), 1);
        assert_eq!(
            digest.duplicate_context.intra_session_repeats[0].read_steps,
            vec![1, 4]
        );
        assert!(
            digest
                .context_bloat
                .iter()
                .any(|b| b.kind == "read_lock_or_generated_file")
        );
        assert!(
            digest
                .context_bloat
                .iter()
                .any(|b| b.kind == "prefix_cache_cliff" && b.step_index == 4)
        );
    }
}
