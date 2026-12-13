//! 图片附件及安全本地选图/拖放推送 DTO（契约见 ADR-0030）。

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

/// 持久化会话图片附件元数据 DTO（不含原图字节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SessionAttachmentDto {
    pub sha256: String,
    pub media_type: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub byte_size: u64,
    pub width: u32,
    pub height: u32,
}

impl From<&SessionAttachmentRecord> for SessionAttachmentDto {
    fn from(record: &SessionAttachmentRecord) -> Self {
        Self {
            sha256: record.sha256.clone(),
            media_type: record.media_type.clone(),
            byte_size: record.byte_size,
            width: record.width,
            height: record.height,
        }
    }
}

impl From<SessionAttachmentRecord> for SessionAttachmentDto {
    fn from(record: SessionAttachmentRecord) -> Self {
        Self::from(&record)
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

/// `read_image_files` 入参；按本地路径读取拖放或选中的候选图片并执行安全校验。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ReadImageFilesInput {
    pub paths: Vec<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub max_count: Option<u32>,
}
