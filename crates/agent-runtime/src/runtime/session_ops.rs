//! 会话列表、详情投影、重命名、删除与工作区绑定操作。

use std::path::Path;
use std::sync::Arc;

use workspace_sandbox::workspace_roots_equivalent;

use crate::dto::{
    DeleteSessionAck, IpcError, RenameSessionInput, SessionDetailDto, SessionIdInput,
    SessionSummaryDto, SetSessionWorkspaceInput, to_ipc_error,
};
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::ChatRuntime;

const SESSION_TITLE_MAX_CHARS: usize = 48;
const SESSION_TITLE_MAX_RENAME_CHARS: usize = 120;

impl ChatRuntime {
    /// 列出全部持久化会话摘要（保持存储层时间降序并附带实时 `isActive` 状态）。
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummaryDto>, IpcError> {
        let records = self
            .sessions
            .storage()
            .list_sessions()
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(records
            .into_iter()
            .map(|record| {
                let is_active = self.sessions.is_active(&record.id);
                SessionSummaryDto::from_record(record, is_active)
            })
            .collect())
    }

    /// 读取指定会话摘要与经安全投影的逻辑回合消息（含压缩检查点与上下文水位）；缺失返回 `INVALID_INPUT`。
    pub async fn get_session_detail(
        &self,
        input: SessionIdInput,
    ) -> Result<SessionDetailDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        self.load_and_project_session_detail(&input.session_id)
            .await
    }

    /// 重命名指定会话：先 `trim()` 校验非空、≤ 120 标量值、无控制字符；不改 `updatedAtMs`；缺失报 `INVALID_INPUT`。
    pub async fn rename_session(
        &self,
        input: RenameSessionInput,
    ) -> Result<SessionSummaryDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let title = validate_rename_title(&input.title)?;
        let Some(updated) = self
            .sessions
            .storage()
            .rename_session(&input.session_id, title)
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };
        let is_active = self.sessions.is_active(&updated.id);
        Ok(SessionSummaryDto::from_record(updated, is_active))
    }

    /// 删除指定会话及其子表：运行中、删除中或更新工作区中同步拒绝 `RUN_ALREADY_ACTIVE`；
    /// 成功删除后立即清空该会话内存“始终允许”规则；缺失会话幂等返回 `{ deleted: false }`。
    pub async fn delete_session(
        &self,
        input: SessionIdInput,
    ) -> Result<DeleteSessionAck, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let _delete_guard = self.sessions.runs().try_acquire_delete(&input.session_id)?;
        let deleted = self
            .sessions
            .storage()
            .delete_session(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        self.approvals.clear_session(&input.session_id);
        // 终止本会话全部 Agent PTY，并将绑定本会话的 User PTY 解绑为全局（不强杀用户进程；ADR-0026 第 4 节）。
        let pty = Arc::clone(self.orchestrator.pty());
        let sid_for_pty = input.session_id.clone();
        tokio::task::spawn_blocking(move || {
            pty.close_agent_sessions_for(&sid_for_pty);
            pty.unbind_user_sessions_for(&sid_for_pty);
        })
        .await
        .map_err(|err| IpcError::internal_error(format!("清理会话终端后台任务异常中止: {err}")))?;
        Ok(DeleteSessionAck { deleted })
    }

    /// 绑定、切换或清空指定会话的工作区根目录（不改动 `updatedAtMs`）。
    ///
    /// 持有 `UpdatingWorkspace` 独占槽位阻断并发运行/删除；成功后立即清除该会话既有内存“始终允许”规则。
    pub async fn set_session_workspace(
        &self,
        input: SetSessionWorkspaceInput,
    ) -> Result<SessionSummaryDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let _ws_guard = self
            .sessions
            .runs()
            .try_acquire_workspace_update(&input.session_id)?;
        let canonical = match input.workspace_root {
            Some(raw) => Some(validate_and_canonicalize_workspace_root(&raw)?),
            None => None,
        };
        let prev_workspace = self
            .sessions
            .storage()
            .get_session(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?
            .and_then(|session| session.workspace_root);
        let Some(updated) = self
            .sessions
            .storage()
            .update_session_workspace(&input.session_id, canonical.as_deref())
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };
        self.approvals.clear_session(&input.session_id);
        // 工作区变更或解除绑定时关闭旧工作区 Agent PTY，确保后续 Agent 命令在目标工作区新建 PTY（ADR-0026 第 4 节）。
        if workspaces_differ(prev_workspace.as_deref(), updated.workspace_root.as_deref()) {
            let pty = Arc::clone(self.orchestrator.pty());
            let sid_for_pty = input.session_id.clone();
            tokio::task::spawn_blocking(move || pty.close_agent_sessions_for(&sid_for_pty))
                .await
                .map_err(|err| {
                    IpcError::internal_error(format!("清理会话终端后台任务异常中止: {err}"))
                })?;
        }
        Ok(SessionSummaryDto::from_record(updated, false))
    }
}

fn workspaces_differ(prev: Option<&str>, next: Option<&str>) -> bool {
    match (prev, next) {
        (None, None) => false,
        (Some(a), Some(b)) => !workspace_roots_equivalent(Path::new(a), Path::new(b)),
        _ => true,
    }
}

fn validate_rename_title(raw: &str) -> Result<&str, IpcError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("会话标题不能为空"));
    }
    if trimmed.chars().count() > SESSION_TITLE_MAX_RENAME_CHARS {
        return Err(IpcError::invalid_input("会话标题不能超过 120 个字符"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("会话标题不能包含控制字符"));
    }
    Ok(trimmed)
}

pub(super) fn derive_session_title(content: &str) -> String {
    let first_line = content.trim().lines().next().unwrap_or("").trim();
    let title: String = first_line.chars().take(SESSION_TITLE_MAX_CHARS).collect();
    if title.is_empty() {
        "新对话".to_owned()
    } else {
        title
    }
}
