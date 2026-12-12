//! 图片附件、安全本地选图/拖放推送与保留期设置 DTO（契约见 ADR-0030）。

use std::fmt;

use agent_core::SessionAttachmentRecord;
use serde::{Deserialize, Serialize};

/// 单张随用户消息上传的图片附件入参；手写 `Debug` 脱敏 `base64_data`。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ImageAttachmentInput {
    pub filename: String,
    pub media_type: String,
    pub base64_data: String,
}

impl fmt::Debug for ImageAttachmentInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageAttachmentInput")
            .field("filename", &self.filename)
            .field("media_type", &self.media_type)
            .field("base64_data", &"[REDACTED]")
            .finish()
    }
}

/// 持久化会话图片附件元数据 DTO（不含原图字节与 `expiredAtMs: null`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SessionAttachmentDto {
    pub id: String,
    pub seq_no: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub message_seq: u64,
    pub filename: String,
    pub media_type: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub byte_size: u64,
    pub width: u32,
    pub height: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub expired_at_ms: Option<i64>,
}

impl From<&SessionAttachmentRecord> for SessionAttachmentDto {
    fn from(record: &SessionAttachmentRecord) -> Self {
        Self {
            id: record.id.clone(),
            seq_no: record.seq_no,
            message_seq: record.message_seq,
            filename: record.filename.clone(),
            media_type: record.media_type.clone(),
            byte_size: record.byte_size,
            width: record.width,
            height: record.height,
            created_at_ms: record.created_at_ms,
            expired_at_ms: record.expired_at_ms,
        }
    }
}

impl From<SessionAttachmentRecord> for SessionAttachmentDto {
    fn from(record: SessionAttachmentRecord) -> Self {
        Self::from(&record)
    }
}

/// 读取单张历史图片原件（Data URL）的入参（校验 `session_id` 归属）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct GetAttachmentDataInput {
    pub session_id: String,
    pub attachment_id: String,
}

/// 附件原件在本地存储的可用状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "AttachmentDataStatus", export_to = "chat/")
)]
pub enum AttachmentDataStatusDto {
    Active,
    Expired,
    Missing,
}

/// `get_attachment_data` 返回体；手写 `Debug` 脱敏 `data_url`。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct AttachmentDataDto {
    pub status: AttachmentDataStatusDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub data_url: Option<String>,
}

impl fmt::Debug for AttachmentDataDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachmentDataDto")
            .field("status", &self.status)
            .field("data_url", &self.data_url.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// `pick_image_files` 入参；`maxCount` 缺省由运行期取 `MAX_IMAGES_PER_MESSAGE`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct PickImageFilesInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub max_count: Option<u32>,
}

/// 经宿主安全校验并读入的单张候选图片；手写 `Debug` 脱敏 `base64_data`。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct PickedImageFileDto {
    pub filename: String,
    pub media_type: String,
    pub width: u32,
    pub height: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub byte_size: u64,
    pub base64_data: String,
}

impl fmt::Debug for PickedImageFileDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PickedImageFileDto")
            .field("filename", &self.filename)
            .field("media_type", &self.media_type)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("byte_size", &self.byte_size)
            .field("base64_data", &"[REDACTED]")
            .finish()
    }
}

/// `pick_image_files` 返回结果；`errors` 为空时省略序列化。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct PickedImageFilesDto {
    pub files: Vec<PickedImageFileDto>,
    pub rejected_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(optional, as = "Option<Vec<String>>"))]
    pub errors: Vec<String>,
}

/// `watch_image_drops` 经 `Channel` 推送的窗口原生图片拖放事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum ImageDropEventDto {
    Enter,
    Leave,
    Drop {
        files: Vec<PickedImageFileDto>,
        rejected_count: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "ts-export", ts(optional, as = "Option<Vec<String>>"))]
        errors: Vec<String>,
    },
}

/// 更新全局图片附件保留天数的入参（`0..=365`，`0` 表示永久保留）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "provider/")
)]
pub struct SetAttachmentRetentionDaysInput {
    pub retention_days: u32,
}
