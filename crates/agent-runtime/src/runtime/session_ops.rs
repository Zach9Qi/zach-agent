//! 会话列表、详情投影、重命名、删除与工作区绑定操作。

use agent_core::ignore_cleanup_err;

use crate::dto::{
    DeleteSessionAck, IpcError, RenameSessionInput, SessionDetailDto, SessionIdInput,
    SessionSummaryDto, SetSessionApprovalModeInput, SetSessionWorkspaceInput, to_ipc_error,
};
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::ChatRuntime;

const SESSION_TITLE_MAX_CHARS: usize = 48;
const SESSION_TITLE_MAX_RENAME_CHARS: usize = 120;

impl ChatRuntime {
    /// 列出全部持久化会话摘要（保持存储层时间降序并附带实时 `isActive` 状态）。
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummaryDto>, IpcError> {
        let storage = self.sessions.storage();
        let records = storage
            .list_sessions()
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let costs = storage
            .load_all_session_costs_micro_usd()
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(records
            .into_iter()
            .map(|record| {
                let is_active = self.sessions.is_active(&record.id);
                let cost = costs.get(&record.id).copied();
                SessionSummaryDto::from_record_with_cost(record, is_active, cost)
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
        let cost = self
            .sessions
            .storage()
            .load_session_cost_micro_usd(&updated.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(SessionSummaryDto::from_record_with_cost(
            updated, is_active, cost,
        ))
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
        let exec_log_dir = self.config.session_exec_log_dir(&input.session_id);
        if exec_log_dir.exists() {
            ignore_cleanup_err(std::fs::remove_dir_all(&exec_log_dir));
        }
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
        let cost = self
            .sessions
            .storage()
            .load_session_cost_micro_usd(&updated.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(SessionSummaryDto::from_record_with_cost(
            updated, false, cost,
        ))
    }

    /// 修改指定会话的持久审批模式（`read_only` / `auto_edit` / `full_auto`；不改动 `updatedAtMs`）。
    ///
    /// 运行、删除、压缩、更新工作区或回退期间同步返回 `RUN_ALREADY_ACTIVE`。
    pub async fn set_session_approval_mode(
        &self,
        input: SetSessionApprovalModeInput,
    ) -> Result<SessionSummaryDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        let _mode_guard = self
            .sessions
            .runs()
            .try_acquire_mode_update(&input.session_id)?;
        let Some(updated) = self
            .sessions
            .storage()
            .update_session_approval_mode(&input.session_id, input.approval_mode)
            .await
            .map_err(|err| to_ipc_error(&err))?
        else {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        };
        let cost = self
            .sessions
            .storage()
            .load_session_cost_micro_usd(&updated.id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        Ok(SessionSummaryDto::from_record_with_cost(
            updated, false, cost,
        ))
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

pub(super) fn derive_session_title(
    content: &str,
    first_attachment_name: Option<&str>,
    has_attachments: bool,
) -> String {
    let first_line = content.trim().lines().next().unwrap_or("").trim();
    let title: String = first_line.chars().take(SESSION_TITLE_MAX_CHARS).collect();
    if !title.is_empty() {
        return title;
    }
    if has_attachments {
        let name_title: String = first_attachment_name
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(SESSION_TITLE_MAX_CHARS)
            .collect();
        return if name_title.is_empty() {
            "图片 #1".to_owned()
        } else {
            name_title
        };
    }
    "新对话".to_owned()
}
