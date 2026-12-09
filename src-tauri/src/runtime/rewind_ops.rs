//! 会话回退预览与三阶段原子执行编排（ADR-0023 第 3、4 节）。
//!
//! 严格通过 `Arc<dyn Storage>` 读写，不直接引用 `storage_sqlite`。
//! 执行顺序严格先盘后库：
//! 1. Phase 1：按每条可还原快照各自的规范化 `workspace_root` 分组核验目录存在并全量只读预检；
//! 2. Phase 2：预检全通过后，合并多工作区根目录（按深度降序）执行单批内存备份、写回/删除与空父目录安全清理；
//! 3. Phase 3：磁盘全部还原成功后调用 `storage.rewind_session_to` 单事务截断并清空本会话审批授权。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use agent_core::{ContentBlock, FileSnapshotPreState, FileSnapshotRecord, Role, StoredMessage};
use tool_fs::{
    RestoreConfig, RestoreExecutionSummary, RestoreFilePlan, execute_restore, preflight_restore,
    snapshot_path_key,
};
use tool_terminal::TERMINAL_TOOL_NAME;

use crate::dto::{
    IpcError, RewindAffectedFileDto, RewindFileActionDto, RewindPreviewDto, RewindSessionInput,
    RewindSessionResultDto, redact_sensitive_text, to_ipc_error,
};
use crate::session_projection::project_session_detail;
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::ChatRuntime;

struct MergedSnapshotEntry {
    workspace_root: String,
    canonical_path: String,
    relative_path: Option<String>,
    inside_workspace: bool,
    path_key: String,
    pre_state: FileSnapshotPreState,
    created_parents: Vec<String>,
}

struct WorkspaceRestoreGroup {
    workspace_root_raw: String,
    plans: Vec<RestoreFilePlan>,
    created_parents: Vec<String>,
}

struct ValidatedRestoreGroup {
    canonical_workspace_root: PathBuf,
    plans: Vec<RestoreFilePlan>,
    created_parents: Vec<String>,
}

struct PreparedRewindPlan {
    target_seq: u64,
    target_turn_seq: u64,
    target_content: String,
    removed_user_turns: usize,
    subsequent_user_turns: usize,
    affected_files: Vec<RewindAffectedFileDto>,
    has_terminal_exec: bool,
    oversized_count: usize,
    restorable_groups: Vec<WorkspaceRestoreGroup>,
}

enum PreflightBlocker {
    InvalidWorkspace(String),
    SecurityOrConflict(String),
}

impl PreflightBlocker {
    fn message(&self) -> &str {
        match self {
            Self::InvalidWorkspace(msg) | Self::SecurityOrConflict(msg) => msg,
        }
    }

    fn into_ipc_error(self) -> IpcError {
        match self {
            Self::InvalidWorkspace(msg) => IpcError::invalid_workspace(msg),
            Self::SecurityOrConflict(msg) => IpcError::internal_error(msg),
        }
    }
}

impl ChatRuntime {
    /// 只读预检回退到指定用户消息的影响清单（受影响文件、后续轮数、是否运行过终端命令及阻断原因）。
    pub async fn preview_rewind(
        &self,
        input: RewindSessionInput,
    ) -> Result<RewindPreviewDto, IpcError> {
        validate_rewind_input(&input)?;
        self.runs.ensure_idle(&input.session_id)?;

        let plan = self
            .prepare_rewind_plan(&input.session_id, &input.message_id)
            .await?;
        let denied_patterns = self.policy_snapshot().denied_path_patterns;
        let groups = plan.restorable_groups;
        let preflight = run_preflight_blocking(groups, denied_patterns).await?;
        let blocked_reason = match preflight {
            Ok(_) => None,
            Err(blocker) => Some(redact_sensitive_text(blocker.message())),
        };

        Ok(RewindPreviewDto {
            session_id: input.session_id,
            message_id: input.message_id,
            target_content: plan.target_content,
            removed_user_turns: plan.removed_user_turns,
            subsequent_user_turns: plan.subsequent_user_turns,
            affected_files: plan.affected_files,
            has_terminal_exec: plan.has_terminal_exec,
            blocked_reason,
        })
    }

    /// 独占持有 `SessionSlot::Rewinding` 执行三阶段安全回退：先全量预检并还原磁盘，再单事务截断存储并清空审批授权。
    pub async fn rewind_session(
        &self,
        input: RewindSessionInput,
    ) -> Result<RewindSessionResultDto, IpcError> {
        validate_rewind_input(&input)?;
        let _rewind_guard = self.runs.try_acquire_rewind(&input.session_id)?;

        let plan = self
            .prepare_rewind_plan(&input.session_id, &input.message_id)
            .await?;
        let denied_patterns = self.policy_snapshot().denied_path_patterns;

        // Phase 1 + Phase 2：先完成全量跨工作区预检与磁盘还原（失败回滚已改文件且绝不进入 Phase 3）。
        let summary =
            execute_groups_restore_blocking(plan.restorable_groups, denied_patterns).await?;

        // Phase 3：单事务截断 messages / traces / file_snapshots 并清空本会话内存审批授权。
        let updated_session = self
            .storage
            .rewind_session_to(&input.session_id, plan.target_seq, plan.target_turn_seq)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        self.session_approvals.clear_session(&input.session_id);

        let remaining_messages = self
            .storage
            .load_messages(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let remaining_traces = self
            .storage
            .load_traces(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let detail = project_session_detail(
            updated_session,
            &remaining_messages,
            &remaining_traces,
            false,
        );

        Ok(RewindSessionResultDto {
            detail,
            restored_prompt: plan.target_content,
            restored_file_count: summary.restored_files,
            deleted_file_count: summary.deleted_files,
            skipped_unrestorable_count: plan.oversized_count,
        })
    }

    async fn prepare_rewind_plan(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<PreparedRewindPlan, IpcError> {
        let Some(_session) = self
            .storage
            .get_session(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{session_id}` 不存在"
            )));
        };

        let mut messages = self
            .storage
            .load_messages(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        messages.sort_by(|a, b| {
            a.seq
                .cmp(&b.seq)
                .then(a.created_at_ms.cmp(&b.created_at_ms))
                .then(a.id.cmp(&b.id))
        });

        let Some(target) = messages
            .iter()
            .find(|item| item.id == message_id && item.session_id == session_id)
        else {
            return Err(IpcError::invalid_input(format!(
                "目标消息 `{message_id}` 不存在于会话 `{session_id}` 中"
            )));
        };
        if target.message.role != Role::User {
            return Err(IpcError::invalid_input(format!(
                "目标消息 `{message_id}` 不是用户消息，无法作为回退锚点"
            )));
        }

        let target_seq = target.seq;
        let target_turn_seq = target.seq;
        let target_content = extract_user_text(target);
        let removed_user_turns = messages
            .iter()
            .filter(|item| item.message.role == Role::User && item.seq >= target_seq)
            .count();
        let subsequent_user_turns = removed_user_turns.saturating_sub(1);

        let traces = self
            .storage
            .load_traces(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let trace_has_terminal = traces.iter().any(|trace| {
            trace.turn_seq >= target_turn_seq
                && trace
                    .tool_calls
                    .iter()
                    .any(|call| call.tool_name == TERMINAL_TOOL_NAME)
        });
        let msg_has_terminal = messages.iter().any(|stored| {
            stored.seq >= target_seq
                && stored.message.content.iter().any(|block| {
                    matches!(
                        block,
                        ContentBlock::ToolUse { name, .. } if name == TERMINAL_TOOL_NAME
                    )
                })
        });
        let has_terminal_exec = trace_has_terminal || msg_has_terminal;

        let snapshots = self
            .storage
            .load_file_snapshots_from(session_id, target_turn_seq)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let merged = merge_cross_turn_snapshots(snapshots);

        let mut affected_files = Vec::with_capacity(merged.len());
        let mut oversized_count = 0usize;
        let mut group_indices: HashMap<String, usize> = HashMap::new();
        let mut restorable_groups: Vec<WorkspaceRestoreGroup> = Vec::new();

        for entry in merged {
            let display_path = if entry.inside_workspace {
                entry
                    .relative_path
                    .clone()
                    .unwrap_or_else(|| entry.canonical_path.clone())
            } else {
                entry.canonical_path.clone()
            };
            let (action, unrestorable_byte_len) = match &entry.pre_state {
                FileSnapshotPreState::Bytes(_) => (RewindFileActionDto::Restore, None),
                FileSnapshotPreState::Absent => (RewindFileActionDto::Delete, None),
                FileSnapshotPreState::Oversized { byte_len } => {
                    oversized_count += 1;
                    (RewindFileActionDto::Unrestorable, Some(*byte_len))
                }
            };

            affected_files.push(RewindAffectedFileDto {
                display_path,
                canonical_path: entry.canonical_path.clone(),
                workspace_root: entry.workspace_root.clone(),
                inside_workspace: entry.inside_workspace,
                action,
                unrestorable_byte_len,
            });

            if matches!(entry.pre_state, FileSnapshotPreState::Oversized { .. }) {
                continue;
            }

            let ws_key = snapshot_path_key(Path::new(&entry.workspace_root));
            let group_idx = match group_indices.get(&ws_key) {
                Some(&idx) => idx,
                None => {
                    let idx = restorable_groups.len();
                    group_indices.insert(ws_key, idx);
                    restorable_groups.push(WorkspaceRestoreGroup {
                        workspace_root_raw: entry.workspace_root.clone(),
                        plans: Vec::new(),
                        created_parents: Vec::new(),
                    });
                    idx
                }
            };
            let group = &mut restorable_groups[group_idx];
            if matches!(entry.pre_state, FileSnapshotPreState::Absent) {
                group.created_parents.extend(entry.created_parents);
            }
            group.plans.push(RestoreFilePlan {
                canonical_path: entry.canonical_path,
                relative_path: entry.relative_path,
                inside_workspace: entry.inside_workspace,
                path_key: entry.path_key,
                pre_state: entry.pre_state,
            });
        }

        Ok(PreparedRewindPlan {
            target_seq,
            target_turn_seq,
            target_content,
            removed_user_turns,
            subsequent_user_turns,
            affected_files,
            has_terminal_exec,
            oversized_count,
            restorable_groups,
        })
    }
}

fn validate_rewind_input(input: &RewindSessionInput) -> Result<(), IpcError> {
    if input.session_id.trim().is_empty() {
        return Err(IpcError::invalid_input("sessionId 不能为空"));
    }
    if input.message_id.trim().is_empty() {
        return Err(IpcError::invalid_input("messageId 不能为空"));
    }
    Ok(())
}

fn extract_user_text(stored: &StoredMessage) -> String {
    let mut parts = Vec::new();
    for block in &stored.message.content {
        if let ContentBlock::Text { text } = block
            && !text.is_empty()
        {
            parts.push(text.as_str());
        }
    }
    parts.join("\n\n")
}

/// 按 `path_key` 合并跨轮快照：保留区间内最早一条快照的 `pre_state` 与归属工作区，
/// 并合并同一 `Absent` 路径在区间内所有 `Absent` 快照记录的 `created_parents`。
fn merge_cross_turn_snapshots(snapshots: Vec<FileSnapshotRecord>) -> Vec<MergedSnapshotEntry> {
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    let mut merged: Vec<MergedSnapshotEntry> = Vec::new();
    for snap in snapshots {
        if let Some(&idx) = index_by_key.get(&snap.path_key) {
            if matches!(merged[idx].pre_state, FileSnapshotPreState::Absent)
                && matches!(snap.pre_state, FileSnapshotPreState::Absent)
            {
                merged[idx].created_parents.extend(snap.created_parents);
            }
            continue;
        }
        let idx = merged.len();
        index_by_key.insert(snap.path_key.clone(), idx);
        let created_parents = if matches!(snap.pre_state, FileSnapshotPreState::Absent) {
            snap.created_parents
        } else {
            Vec::new()
        };
        merged.push(MergedSnapshotEntry {
            workspace_root: snap.workspace_root,
            canonical_path: snap.canonical_path,
            relative_path: snap.relative_path,
            inside_workspace: snap.inside_workspace,
            path_key: snap.path_key,
            pre_state: snap.pre_state,
            created_parents,
        });
    }
    merged
}

fn preflight_groups_sync(
    groups: Vec<WorkspaceRestoreGroup>,
    denied_patterns: &[String],
) -> Result<Vec<ValidatedRestoreGroup>, PreflightBlocker> {
    let mut validated = Vec::with_capacity(groups.len());
    for group in groups {
        let canonical_ws = validate_and_canonicalize_workspace_root(&group.workspace_root_raw)
            .map_err(|err| {
                PreflightBlocker::InvalidWorkspace(format!(
                    "历史工作区目录不可用（{}）：{}",
                    group.workspace_root_raw, err.message
                ))
            })?;
        let config = RestoreConfig::new(&canonical_ws)
            .with_denied_path_patterns(denied_patterns.iter().cloned());
        preflight_restore(&config, &group.plans).map_err(PreflightBlocker::SecurityOrConflict)?;
        validated.push(ValidatedRestoreGroup {
            canonical_workspace_root: PathBuf::from(canonical_ws),
            plans: group.plans,
            created_parents: group.created_parents,
        });
    }
    Ok(validated)
}

async fn run_preflight_blocking(
    groups: Vec<WorkspaceRestoreGroup>,
    denied_patterns: Vec<String>,
) -> Result<Result<Vec<ValidatedRestoreGroup>, PreflightBlocker>, IpcError> {
    if groups.is_empty() {
        return Ok(Ok(Vec::new()));
    }
    tokio::task::spawn_blocking(move || preflight_groups_sync(groups, &denied_patterns))
        .await
        .map_err(|err| IpcError::internal_error(format!("回退预检后台任务异常中止: {err}")))
}

async fn execute_groups_restore_blocking(
    groups: Vec<WorkspaceRestoreGroup>,
    denied_patterns: Vec<String>,
) -> Result<RestoreExecutionSummary, IpcError> {
    if groups.is_empty() {
        return Ok(RestoreExecutionSummary::default());
    }
    tokio::task::spawn_blocking(move || {
        // 先逐工作区独立做 Phase 1 预检，确保每条区内快照严格受其自身工作区边界约束。
        let validated = preflight_groups_sync(groups, &denied_patterns)
            .map_err(PreflightBlocker::into_ipc_error)?;
        if validated.is_empty() {
            return Ok(RestoreExecutionSummary::default());
        }

        // 再将全部已验证工作区按路径深度由深到浅去重排序，合并为单批 execute_restore 执行，
        // 既避免嵌套工作区误匹配浅层根，又保证跨工作区中途失败时的整批内存回滚原子性。
        let mut unique_roots: Vec<PathBuf> = Vec::new();
        let mut seen_root_keys: HashSet<String> = HashSet::new();
        let mut all_plans: Vec<RestoreFilePlan> = Vec::new();
        let mut all_created_parents: Vec<String> = Vec::new();

        for group in validated {
            let key = snapshot_path_key(&group.canonical_workspace_root);
            if seen_root_keys.insert(key) {
                unique_roots.push(group.canonical_workspace_root);
            }
            all_plans.extend(group.plans);
            all_created_parents.extend(group.created_parents);
        }

        unique_roots.sort_by(|a, b| {
            b.components()
                .count()
                .cmp(&a.components().count())
                .then_with(|| snapshot_path_key(a).cmp(&snapshot_path_key(b)))
        });

        let mut roots_iter = unique_roots.into_iter();
        let primary_root = roots_iter
            .next()
            .ok_or_else(|| IpcError::internal_error("缺少有效的还原工作区根目录"))?;
        let combined_config = RestoreConfig::new(primary_root)
            .with_extra_allowed_roots(roots_iter)
            .with_denied_path_patterns(denied_patterns);

        execute_restore(&combined_config, &all_plans, &all_created_parents)
            .map_err(IpcError::internal_error)
    })
    .await
    .map_err(|err| IpcError::internal_error(format!("文件回退后台任务异常中止: {err}")))?
}
