//! 运行期图片附件安全本地读入与后台 LRU/孤儿清扫接口（ADR-0031）。

use std::path::PathBuf;

use agent_core::{AttachmentCleanupReport, MAX_IMAGES_PER_MESSAGE, MAX_TOTAL_ATTACHMENT_BYTES};

use crate::dto::{IpcError, PickedImageFilesDto, to_ipc_error};

use super::ChatRuntime;
use super::image_intake::intake_image_pathbufs;

impl ChatRuntime {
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
