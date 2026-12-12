//! 运行期图片附件原件读取、保留期限配置与启动后台清理接口（ADR-0030）。

use std::path::PathBuf;

use agent_core::{
    AttachmentCleanupReport, AttachmentContent, MAX_IMAGES_PER_MESSAGE, MAX_TOTAL_ATTACHMENT_BYTES,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use runtime_config::validate_attachment_retention_days;

use crate::dto::{
    AttachmentDataDto, AttachmentDataStatusDto, GetAttachmentDataInput, IpcError,
    PickedImageFilesDto, RuntimeStatusDto, SetAttachmentRetentionDaysInput, to_ipc_error,
};

use super::ChatRuntime;
use super::image_intake::intake_image_pathbufs;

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
            Some(AttachmentContent::Expired { .. }) => Ok(AttachmentDataDto {
                status: AttachmentDataStatusDto::Expired,
                data_url: None,
            }),
            Some(AttachmentContent::Missing { .. }) => Ok(AttachmentDataDto {
                status: AttachmentDataStatusDto::Missing,
                data_url: None,
            }),
            None => Err(IpcError::invalid_input(format!(
                "会话 `{}` 中不存在附件 `{}`",
                input.session_id, input.attachment_id
            ))),
        }
    }

    /// 更新全局图片附件保留天数（`0..=365`，`0` 表示永久保留）并返回最新状态摘要。
    pub async fn set_attachment_retention_days(
        &self,
        input: SetAttachmentRetentionDaysInput,
    ) -> Result<RuntimeStatusDto, IpcError> {
        let retention_days = validate_attachment_retention_days(input.retention_days)?;
        self.update_settings_and_status(|settings| {
            settings.attachment_retention_days = retention_days;
        })
        .await
    }

    /// 依据当前保留期配置、`500 MiB` 配额上限与运行中会话集合执行一次过期/LRU/孤儿清扫。
    pub async fn cleanup_attachments_now(
        &self,
        now_ms: i64,
    ) -> Result<AttachmentCleanupReport, IpcError> {
        let retention_days = self.config.settings_snapshot().attachment_retention_days;
        let running_ids = self.sessions.active_session_ids();
        self.sessions
            .storage()
            .cleanup_attachments(
                retention_days,
                MAX_TOTAL_ATTACHMENT_BYTES,
                &running_ids,
                now_ms,
            )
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
