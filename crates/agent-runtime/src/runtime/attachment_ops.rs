//! 运行期图片附件原件读取、安全本地读入与后台 LRU/孤儿清扫接口（ADR-0030）。

use std::path::PathBuf;

use agent_core::{
    AttachmentCleanupReport, AttachmentContent, ContentBlock, MAX_IMAGES_PER_MESSAGE,
    MAX_TOTAL_ATTACHMENT_BYTES, StoredMessage, ToolImageRef, ToolResultContent,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::dto::{
    AttachmentDataDto, AttachmentDataStatusDto, GetAttachmentDataInput, IpcError,
    PickedImageFilesDto, to_ipc_error,
};

use super::ChatRuntime;
use super::image_intake::intake_image_pathbufs;

fn session_history_has_attachment_ref(messages: &[StoredMessage], attachment_id: &str) -> bool {
    messages.iter().any(|stored| {
        stored.message.content.iter().any(|block| match block {
            ContentBlock::ImageRef {
                attachment_id: block_id,
                ..
            } => block_id == attachment_id,
            ContentBlock::ToolResult { content, .. } => content.iter().any(|item| {
                matches!(
                    item,
                    ToolResultContent::ImageRef(ToolImageRef::Attachment {
                        attachment_id: block_id,
                        ..
                    }) if block_id == attachment_id
                )
            }),
            _ => false,
        })
    })
}

impl ChatRuntime {
    /// 读取指定会话内单张历史图片的 Data URL 原件；校验会话存在性与附件归属。
    pub async fn get_attachment_data(
        &self,
        input: GetAttachmentDataInput,
    ) -> Result<AttachmentDataDto, IpcError> {
        if input.session_id.trim().is_empty() {
            return Err(IpcError::invalid_input("sessionId 不能为空"));
        }
        if input.attachment_id.trim().is_empty() {
            return Err(IpcError::invalid_input("attachmentId 不能为空"));
        }
        let storage = self.sessions.storage();
        if storage
            .get_session(&input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?
            .is_none()
        {
            return Err(IpcError::invalid_input(format!(
                "会话 `{}` 不存在",
                input.session_id
            )));
        }

        let loaded = storage
            .load_attachment(&input.session_id, &input.attachment_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        match loaded {
            Some(AttachmentContent::Active { record, bytes }) => Ok(AttachmentDataDto {
                status: AttachmentDataStatusDto::Active,
                data_url: Some(format!(
                    "data:{};base64,{}",
                    record.media_type,
                    STANDARD.encode(&bytes)
                )),
            }),
            Some(AttachmentContent::Missing { .. }) => Ok(AttachmentDataDto {
                status: AttachmentDataStatusDto::Missing,
                data_url: None,
            }),
            None => {
                // LRU 直接清理后 `session_attachments` 引用行不再存在，回查本会话历史消息确认归属。
                let messages = storage
                    .load_messages(&input.session_id)
                    .await
                    .map_err(|err| to_ipc_error(&err))?;
                if session_history_has_attachment_ref(&messages, &input.attachment_id) {
                    Ok(AttachmentDataDto {
                        status: AttachmentDataStatusDto::Missing,
                        data_url: None,
                    })
                } else {
                    Err(IpcError::invalid_input(format!(
                        "会话 `{}` 中不存在附件 `{}`",
                        input.session_id, input.attachment_id
                    )))
                }
            }
        }
    }

    /// 依据 `500 MiB` 配额上限与运行中会话集合执行一次 LRU 与孤儿/临时文件清扫。
    pub async fn cleanup_attachments_now(&self) -> Result<AttachmentCleanupReport, IpcError> {
        let running_ids = self.sessions.active_session_ids();
        self.sessions
            .storage()
            .cleanup_attachments(MAX_TOTAL_ATTACHMENT_BYTES, &running_ids)
            .await
            .map_err(|err| to_ipc_error(&err))
    }

    /// 使用当前 `policy.protected_paths` 安全读入宿主选图框或窗口拖放传递的本地图片路径。
    pub fn intake_image_files(
        &self,
        paths: &[PathBuf],
        max_count: Option<u32>,
    ) -> Result<PickedImageFilesDto, IpcError> {
        let cap = match max_count {
            None => MAX_IMAGES_PER_MESSAGE,
            Some(0) => return Err(IpcError::invalid_input("maxCount 必须至少为 1")),
            Some(n) => usize::try_from(n)
                .unwrap_or(MAX_IMAGES_PER_MESSAGE)
                .min(MAX_IMAGES_PER_MESSAGE),
        };
        let policy = self.config.policy_snapshot();
        Ok(intake_image_pathbufs(paths, &policy.protected_paths, cap))
    }
}
